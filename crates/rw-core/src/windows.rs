//! The real Windows service manager.

use std::{
    io, ptr, thread,
    time::{Duration, Instant},
};

use windows_service::{
    service::{Service, ServiceAccess, ServiceStartType, ServiceState},
    service_manager::{ServiceManager, ServiceManagerAccess},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_CANNOT_ACCEPT_CTRL,
        ERROR_SERVICE_NOT_ACTIVE,
    },
    System::Services::{
        ChangeServiceConfigW, QueryServiceConfig2W, SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
        SERVICE_DELAYED_AUTO_START_INFO, SERVICE_NO_CHANGE,
    },
};

use crate::{Result, Settings, Start, swap::Services};

/// How long a service gets to start or stop.
const PATIENCE: Duration = Duration::from_secs(30);

pub struct Windows {
    manager: ServiceManager,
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

/// Treats one Windows error as success.
fn allow(result: windows_service::Result<()>, code: u32) -> windows_service::Result<()> {
    match result {
        Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(code as i32) => Ok(()),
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
