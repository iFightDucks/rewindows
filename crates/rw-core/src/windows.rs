//! The real Windows service manager.

use std::{
    ffi::OsString,
    io,
    path::PathBuf,
    ptr, thread,
    time::{Duration, Instant},
};

use windows_service::{
    service::{
        Service, ServiceAccess, ServiceAction, ServiceErrorControl, ServiceExitCode,
        ServiceFailureActions, ServiceFailureResetPeriod, ServiceInfo, ServiceSidType,
        ServiceStartType, ServiceState, ServiceType,
    },
    service_manager::{ServiceManager, ServiceManagerAccess},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_CANNOT_ACCEPT_CTRL,
        ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_MARKED_FOR_DELETE, ERROR_SERVICE_NOT_ACTIVE,
        LocalFree,
    },
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        DACL_SECURITY_INFORMATION,
    },
    Storage::FileSystem::WRITE_DAC,
    System::Registry::{
        HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, RegCloseKey, RegFlushKey, RegOpenKeyExW,
    },
    System::Services::{
        ChangeServiceConfig2W, ChangeServiceConfigW, QueryServiceConfig2W,
        SERVICE_CONFIG_DELAYED_AUTO_START_INFO, SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO,
        SERVICE_DELAYED_AUTO_START_INFO, SERVICE_NO_CHANGE, SERVICE_REQUIRED_PRIVILEGES_INFOW,
        SetServiceObjectSecurity,
    },
};

use crate::{Result, Settings, Start, install::State, swap::Services};

/// How long a service gets to start or stop.
const PATIENCE: Duration = Duration::from_secs(30);

pub struct Windows {
    manager: ServiceManager,
}

/// A service of ours, to be created.
pub struct New<'a> {
    pub name: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    pub program: PathBuf,
    pub arguments: &'a [&'a str],
    /// `None` is the system itself, which may do anything.
    pub account: Option<&'a str>,
    /// Starts with Windows. Otherwise only when asked to.
    pub automatic: bool,
    /// The only special rights it keeps, of those its account has. Empty is all of them.
    pub rights: &'a [&'a str],
    /// What Windows does after each crash within a day. The last one is repeated.
    pub after_crash: Vec<ServiceAction>,
    /// What `RunCommand` runs, with the rights of this service.
    pub command: Option<OsString>,
}

impl Windows {
    pub fn connect() -> Result<Self> {
        let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
            .map_err(|e| explain("the service manager", e))?;
        Ok(Self { manager })
    }

    /// Fails if we don't have the rights to change this service.
    pub fn check_rights(&self, service: &str) -> Result<()> {
        let access = ServiceAccess::CHANGE_CONFIG | ServiceAccess::START | ServiceAccess::STOP;
        self.open(service, access).map(drop)
    }

    pub fn exists(&self, service: &str) -> Result<bool> {
        match self
            .manager
            .open_service(service, ServiceAccess::QUERY_STATUS)
        {
            Ok(_) => Ok(true),
            Err(e) if is(&e, ERROR_SERVICE_DOES_NOT_EXIST) => Ok(false),
            Err(e) => Err(explain(service, e)),
        }
    }

    /// How a service of ours is doing.
    pub fn state(&self, service: &str) -> Result<State> {
        if !self.exists(service)? {
            return Ok(State::Failed);
        }
        let status = self
            .open(service, ServiceAccess::QUERY_STATUS)?
            .query_status()
            .map_err(|e| explain(service, e))?;
        Ok(match (status.current_state, status.exit_code) {
            (ServiceState::Stopped, ServiceExitCode::Win32(0)) => State::Stopped,
            (ServiceState::Stopped, _) => State::Failed,
            _ => State::Running,
        })
    }

    /// Asks Windows to start a service that ends by itself, and doesn't wait. Fine if it is
    /// already running.
    pub fn call(&self, service: &str) -> Result<()> {
        let handle = self.open(service, ServiceAccess::START)?;
        allow(handle.start::<&str>(&[]), ERROR_SERVICE_ALREADY_RUNNING)
            .map_err(|e| explain(service, e))
    }

    /// Returns once a service that ends by itself has done so. Fine if there is no such service.
    pub fn wait_for(&self, service: &str) -> Result<()> {
        let end = Instant::now() + PATIENCE;
        while self.exists(service)? && self.read(service)?.running {
            if Instant::now() > end {
                let seconds = PATIENCE.as_secs();
                return Err(format!("{service} is still busy after {seconds} seconds").into());
            }
            thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    /// Creates a service, but doesn't start it.
    pub fn create(&self, new: &New) -> Result<()> {
        let failed = |e| explain(new.name, e);
        let access = ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE;
        let manager = ServiceManager::local_computer(None::<&str>, access).map_err(failed)?;
        let info = ServiceInfo {
            name: new.name.into(),
            display_name: new.title.into(),
            service_type: ServiceType::OWN_PROCESS,
            start_type: if new.automatic {
                ServiceStartType::AutoStart
            } else {
                ServiceStartType::OnDemand
            },
            error_control: ServiceErrorControl::Normal,
            executable_path: new.program.clone(),
            launch_arguments: new.arguments.iter().map(Into::into).collect(),
            dependencies: vec![],
            account_name: new.account.map(Into::into),
            account_password: None,
        };
        // Windows wants to be asked for START as well before it accepts "restart" after a crash.
        let access = ServiceAccess::CHANGE_CONFIG | ServiceAccess::START;
        let end = Instant::now() + PATIENCE;
        let handle = loop {
            match manager.create_service(&info, access) {
                // One with this name was just deleted, and something still has it open.
                Err(e) if is(&e, ERROR_SERVICE_MARKED_FOR_DELETE) && Instant::now() < end => {
                    thread::sleep(Duration::from_millis(200));
                }
                result => break result.map_err(failed)?,
            }
        };
        handle.set_description(new.description).map_err(failed)?;
        // Gives the service an identity of its own, so that others can give rights to just this one.
        handle
            .set_config_service_sid_info(ServiceSidType::Unrestricted)
            .map_err(failed)?;
        handle
            .update_failure_actions(ServiceFailureActions {
                reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(86_400)),
                reboot_msg: None,
                command: new.command.clone(),
                actions: Some(new.after_crash.clone()),
            })
            .map_err(failed)?;
        // Stopping with an error counts as a crash too.
        handle
            .set_failure_actions_on_non_crash_failures(true)
            .map_err(failed)?;
        if !new.rights.is_empty() {
            keep_only(&handle, new.rights).map_err(|e| format!("{}: {e}", new.name))?;
        }
        Ok(())
    }

    /// Returns false if there is no such service. One that still runs disappears once it stops.
    pub fn delete(&self, service: &str) -> Result<bool> {
        if !self.exists(service)? {
            return Ok(false);
        }
        let handle = self.open(service, ServiceAccess::DELETE)?;
        match handle.delete() {
            Err(e) if !is(&e, ERROR_SERVICE_MARKED_FOR_DELETE) => Err(explain(service, e)),
            _ => Ok(true),
        }
    }

    /// Replaces who may do what with a service. The rules are in Windows' own notation, SDDL.
    pub fn set_rules(&self, service: &str, rules: &str) -> Result<()> {
        let handle = self.open(service, ServiceAccess::from_bits_retain(WRITE_DAC))?;
        let mut descriptor = ptr::null_mut();
        // SAFETY: the text ends in a zero, and Windows' copy of the rules is freed once.
        let result = unsafe {
            check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(rules).as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            ))
            .and_then(|()| {
                let result = check(SetServiceObjectSecurity(
                    handle.raw_handle(),
                    DACL_SECURITY_INFORMATION,
                    descriptor,
                ));
                LocalFree(descriptor);
                result
            })
        };
        result.map_err(|e| format!("{service}: {e}").into())
    }

    fn open(&self, service: &str, access: ServiceAccess) -> Result<Service> {
        self.manager
            .open_service(service, access)
            .map_err(|e| explain(service, e))
    }
}

impl Services for Windows {
    fn read(&self, service: &str) -> Result<Settings> {
        let access = ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS;
        let handle = self.open(service, access)?;
        let config = handle.query_config().map_err(|e| explain(service, e))?;
        let start = match config.start_type {
            ServiceStartType::AutoStart if is_delayed(&handle)? => Start::AutomaticDelayed,
            ServiceStartType::AutoStart => Start::Automatic,
            ServiceStartType::OnDemand => Start::Manual,
            ServiceStartType::Disabled => Start::Disabled,
            ServiceStartType::SystemStart | ServiceStartType::BootStart => {
                return Err(format!("{service} is a driver, and those are left alone").into());
            }
        };
        let running = state(&handle, service)? != ServiceState::Stopped;
        Ok(Settings { start, running })
    }

    /// Changes the start mode and nothing else. windows-service's own `change_config` writes every
    /// setting again, and would put quotes around a whole `svchost.exe -k LocalService` line.
    fn set_start(&self, service: &str, start: Start) -> Result<()> {
        let access = ServiceAccess::CHANGE_CONFIG | ServiceAccess::QUERY_CONFIG;
        let handle = self.open(service, access)?;
        let raw = match start {
            Start::Automatic | Start::AutomaticDelayed => ServiceStartType::AutoStart,
            Start::Manual => ServiceStartType::OnDemand,
            Start::Disabled => ServiceStartType::Disabled,
        };
        // SAFETY: the handle is open, and Windows takes null as "leave this as it is".
        let ok = unsafe {
            ChangeServiceConfigW(
                handle.raw_handle(),
                SERVICE_NO_CHANGE,
                raw.to_raw(),
                SERVICE_NO_CHANGE,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
            )
        };
        if ok == 0 {
            return Err(explain(
                service,
                windows_service::Error::Winapi(io::Error::last_os_error()),
            ));
        }
        let delayed = start == Start::AutomaticDelayed;
        // Only when it differs, because writing it adds a value that may not have been there.
        if raw == ServiceStartType::AutoStart && is_delayed(&handle)? != delayed {
            handle
                .set_delayed_auto_start(delayed)
                .map_err(|e| explain(service, e))?;
        }
        Ok(())
    }

    fn start(&self, service: &str) -> Result<()> {
        let handle = self.open(service, ServiceAccess::START | ServiceAccess::QUERY_STATUS)?;
        let end = Instant::now() + PATIENCE;
        let mut asked = false;
        while Instant::now() < end {
            match state(&handle, service)? {
                ServiceState::Running => return Ok(()),
                ServiceState::Stopped if asked => {
                    return Err(format!("{service} started, then stopped by itself").into());
                }
                ServiceState::Stopped => {
                    asked = true;
                    allow(handle.start::<&str>(&[]), ERROR_SERVICE_ALREADY_RUNNING)
                        .map_err(|e| explain(service, e))?;
                }
                _ => thread::sleep(Duration::from_millis(100)),
            }
        }
        Err(format!(
            "{service} did not start within {} seconds",
            PATIENCE.as_secs()
        )
        .into())
    }

    fn stop(&self, service: &str) -> Result<()> {
        let handle = self.open(service, ServiceAccess::STOP | ServiceAccess::QUERY_STATUS)?;
        let end = Instant::now() + PATIENCE;
        while Instant::now() < end {
            match state(&handle, service)? {
                ServiceState::Stopped => return Ok(()),
                ServiceState::Running | ServiceState::Paused => {
                    let result = allow(handle.stop().map(drop), ERROR_SERVICE_NOT_ACTIVE);
                    // Too busy to listen right now, so ask again.
                    allow(result, ERROR_SERVICE_CANNOT_ACCEPT_CTRL)
                        .map_err(|e| explain(service, e))?;
                }
                _ => {}
            }
            thread::sleep(Duration::from_millis(100));
        }
        Err(format!(
            "{service} did not stop within {} seconds",
            PATIENCE.as_secs()
        )
        .into())
    }

    fn settle(&self) -> Result<()> {
        let mut key = ptr::null_mut();
        // SAFETY: the text ends in a zero, and the key is closed once.
        let error = unsafe {
            match RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                wide("SYSTEM").as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut key,
            ) {
                0 => {
                    let error = RegFlushKey(key);
                    RegCloseKey(key);
                    error
                }
                error => error,
            }
        };
        match error {
            0 => Ok(()),
            e => {
                let e = io::Error::from_raw_os_error(e as i32);
                Err(format!("writing the settings to the disk: {e}").into())
            }
        }
    }
}

fn state(handle: &Service, service: &str) -> Result<ServiceState> {
    let status = handle.query_status().map_err(|e| explain(service, e))?;
    Ok(status.current_state)
}

/// "Automatic (Delayed Start)" is stored apart from the start mode.
fn is_delayed(handle: &Service) -> Result<bool> {
    let mut info = SERVICE_DELAYED_AUTO_START_INFO::default();
    let mut needed = 0;
    // SAFETY: the handle is open, and the buffer is exactly the structure this question fills in.
    let ok = unsafe {
        QueryServiceConfig2W(
            handle.raw_handle(),
            SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
            ptr::from_mut(&mut info).cast(),
            size_of_val(&info) as u32,
            &mut needed,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(info.fDelayedAutostart != 0)
}

/// Windows takes every other special right away when it starts the service.
fn keep_only(handle: &Service, rights: &[&str]) -> io::Result<()> {
    // Each name ends in a zero, and so does the whole list.
    let mut list: Vec<u16> = rights.iter().flat_map(|right| wide(right)).collect();
    list.push(0);
    let info = SERVICE_REQUIRED_PRIVILEGES_INFOW {
        pmszRequiredPrivileges: list.as_mut_ptr(),
    };
    // SAFETY: the handle is open, and the list lives until the call is over.
    check(unsafe {
        ChangeServiceConfig2W(
            handle.raw_handle(),
            SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO,
            ptr::from_ref(&info).cast(),
        )
    })
}

/// Text the way Windows wants it.
pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn is(error: &windows_service::Error, code: u32) -> bool {
    matches!(error, windows_service::Error::Winapi(e) if e.raw_os_error() == Some(code as i32))
}

/// Treats one Windows error as success.
fn allow(result: windows_service::Result<()>, code: u32) -> windows_service::Result<()> {
    match result {
        Err(e) if is(&e, code) => Ok(()),
        result => result,
    }
}

/// Says which service it was about. The library hides the useful part of its errors.
fn explain(service: &str, error: windows_service::Error) -> Box<dyn std::error::Error> {
    match error {
        windows_service::Error::Winapi(e)
            if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) =>
        {
            format!("changing {service} needs administrator rights").into()
        }
        windows_service::Error::Winapi(e) => format!("{service}: {e}").into(),
        e => format!("{service}: {e}").into(),
    }
}

/// These only read. Everything that changes a service is tested by lab/test-undo.ps1, in the test machine.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_service_every_windows_runs() {
        let event_log = Windows::connect().unwrap().read("EventLog").unwrap();
        let expected = Settings {
            start: Start::Automatic,
            running: true,
        };
        assert_eq!(event_log, expected);
    }

    #[test]
    fn knows_how_a_service_is_doing() {
        let windows = Windows::connect().unwrap();
        assert_eq!(windows.state("EventLog").unwrap(), State::Running);
        let missing = windows.state("rewindows-no-such-service").unwrap();
        assert_eq!(missing, State::Failed);
        windows.wait_for("rewindows-no-such-service").unwrap();
    }

    #[test]
    fn names_the_service_that_does_not_exist() {
        let error = Windows::connect()
            .unwrap()
            .read("rewindows-no-such-service")
            .unwrap_err()
            .to_string();
        assert!(error.contains("rewindows-no-such-service"), "{error}");
        assert!(error.contains("1060"), "{error}");
    }
}
