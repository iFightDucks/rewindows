//! A tiny service that proves the route every later piece will take:
//! install, run, survive a restart, uninstall without leaving anything behind.

mod files;

use std::{
    env,
    error::Error,
    ffi::OsString,
    path::PathBuf,
    process::ExitCode,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use files::Places;
use windows_service::{
    define_windows_service,
    service::{
        Service, ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl,
        ServiceExitCode, ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
    service_manager::{ServiceManager, ServiceManagerAccess},
};

const NAME: &str = "rewindows-hello";
const TITLE: &str = "rewindows hello (test)";
/// Windows' error number for "no service has that name".
const NO_SUCH_SERVICE: i32 = 1060;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> ExitCode {
    let result = match env::args().nth(1).as_deref() {
        Some("install") => install(),
        Some("status") => status(),
        Some("uninstall") => uninstall(),
        // Windows starts the service with this one.
        Some("run") => service_dispatcher::start(NAME, ffi_service_main).map_err(Into::into),
        _ => {
            eprintln!("usage: rw-hello install | status | uninstall");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("failed: {}", explain(e.as_ref()));
            ExitCode::FAILURE
        }
    }
}

fn install() -> Result<()> {
    let access = ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE;
    let manager = ServiceManager::local_computer(None::<&str>, access)?;
    if find(&manager, ServiceAccess::QUERY_STATUS)?.is_some() {
        return Err("already installed".into());
    }
    let places = places()?;
    let started = places
        .copy_program(&env::current_exe()?)
        .map_err(Into::into)
        .and_then(|()| create_and_start(&manager, &places));
    if started.is_err() {
        // Leave nothing half-installed.
        let _ = uninstall();
    }
    started?;
    println!("installed and running");
    Ok(())
}

fn create_and_start(manager: &ServiceManager, places: &Places) -> Result<()> {
    let info = ServiceInfo {
        name: NAME.into(),
        display_name: TITLE.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: places.exe(),
        launch_arguments: vec!["run".into()],
        dependencies: vec![],
        // An account with few rights: it can't change the system.
        account_name: Some("NT AUTHORITY\\LocalService".into()),
        account_password: None,
    };
    let service =
        manager.create_service(&info, ServiceAccess::START | ServiceAccess::QUERY_STATUS)?;
    service.start::<&str>(&[])?;
    wait_for(&service, ServiceState::Running)
}

fn status() -> Result<()> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    match find(&manager, ServiceAccess::QUERY_STATUS)? {
        Some(service) => println!("{:?}", service.query_status()?.current_state),
        None => println!("not installed"),
    }
    Ok(())
}

/// Also cleans up after an install that stopped halfway.
fn uninstall() -> Result<()> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    let access = ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE;
    if let Some(service) = find(&manager, access)? {
        if service.query_status()?.current_state != ServiceState::Stopped {
            service.stop()?;
            wait_for(&service, ServiceState::Stopped)?;
        }
        service.delete()?;
    }
    places()?.remove()?;
    println!("uninstalled");
    Ok(())
}

fn find(manager: &ServiceManager, access: ServiceAccess) -> Result<Option<Service>> {
    match manager.open_service(NAME, access) {
        Ok(service) => Ok(Some(service)),
        Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(NO_SUCH_SERVICE) => {
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

fn wait_for(service: &Service, wanted: ServiceState) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end {
        if service.query_status()?.current_state == wanted {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(200));
    }
    Err(format!("the service did not reach {wanted:?} within 15 seconds").into())
}

fn places() -> Result<Places> {
    let folder = |name: &str| {
        env::var_os(name)
            .map(PathBuf::from)
            .ok_or(format!("{name} is not set"))
    };
    Ok(Places::new(
        &folder("ProgramFiles")?,
        &folder("ProgramData")?,
    ))
}

/// The service library hides the useful part of an error in its source.
fn explain(error: &dyn Error) -> String {
    match error.source() {
        Some(source) => format!("{error}: {source}"),
        None => error.to_string(),
    }
}

define_windows_service!(ffi_service_main, service_main);

fn service_main(_arguments: Vec<OsString>) {
    if let Err(e) = serve()
        && let Ok(places) = places()
    {
        let _ = places.note(&format!("failed: {}", explain(e.as_ref())));
    }
}

fn serve() -> Result<()> {
    let (stop, stopped) = mpsc::channel();
    let handle = service_control_handler::register(NAME, move |event| match event {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = stop.send(());
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })?;
    let report = |current_state, controls_accepted, code| {
        handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state,
            controls_accepted,
            exit_code: ServiceExitCode::Win32(code),
            checkpoint: 0,
            wait_hint: Duration::ZERO,
            process_id: None,
        })
    };

    let places = places()?;
    let accepted = ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN;
    let result = places.note("started").and_then(|()| {
        report(ServiceState::Running, accepted, 0).map_err(std::io::Error::other)?;
        let _ = stopped.recv();
        places.note("stopped")
    });
    // Always tell Windows we stopped, with an error number if something went wrong.
    let code = result
        .as_ref()
        .err()
        .map_or(0, |e| e.raw_os_error().unwrap_or(1) as u32);
    report(ServiceState::Stopped, ServiceControlAccept::empty(), code)?;
    Ok(result?)
}
