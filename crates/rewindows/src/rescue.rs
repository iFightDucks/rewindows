//! The rescue service. Windows starts it when one of ours keeps crashing, see ours.rs. The clock
//! service also starts it when Windows has switched its own back on.

use std::{ffi::OsString, sync::OnceLock, time::Duration};

use rw_core::{
    Result, Start,
    install::{self, Found},
    log,
    swap::Services,
    windows::Windows,
};
use windows_service::{
    define_windows_service,
    service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
};

use crate::{
    journal,
    ours::{Here, Own, find},
};

/// Windows starts our services again five seconds after a crash.
const PATIENCE: Duration = Duration::from_secs(15);

/// Windows calls `service_main` without telling which one of ours it is about.
static OWN: OnceLock<&Own> = OnceLock::new();

define_windows_service!(ffi_service_main, service_main);

/// Only works when Windows starts it.
pub fn run(name: &str) -> Result<()> {
    let own = find(name)?;
    let _ = OWN.set(own);
    Ok(service_dispatcher::start(own.rescue, ffi_service_main)?)
}

fn service_main(_arguments: Vec<OsString>) {
    let Some(own) = OWN.get() else { return };
    let handle = service_control_handler::register(own.rescue, |control| match control {
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    });
    let Ok(handle) = handle else { return };
    let report = |current_state, code| {
        let _ = handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state,
            // It is over in seconds, and being stopped halfway helps nobody.
            controls_accepted: ServiceControlAccept::empty(),
            exit_code: ServiceExitCode::Win32(code),
            checkpoint: 0,
            wait_hint: Duration::ZERO,
            process_id: None,
        });
    };
    report(ServiceState::Running, 0);
    // An error makes Windows start this again.
    report(ServiceState::Stopped, u32::from(!help(own)));
}

/// Returns false if it has to be tried again.
fn help(own: &'static Own) -> bool {
    let (ours, theirs) = (own.name, own.windows_name);
    match check(own) {
        Ok(found) => {
            if found.back_on {
                log::info(&format!(
                    "Windows had switched {theirs} back on. It is off again."
                ));
            }
            if !found.failed {
                return true;
            }
        }
        Err(e) => {
            log::warn(&format!(
                "{theirs} could not be kept off: {e}. Trying again in a minute."
            ));
            return false;
        }
    }
    match bring_back(own) {
        Ok(()) => {
            log::warn(&format!(
                "The Rust {ours} kept crashing, so it was removed. {theirs} is back."
            ));
            true
        }
        Err(e) => {
            log::warn(&format!(
                "The Rust {ours} kept crashing, and {theirs} could not be put back: {e}. Trying again in a minute."
            ));
            false
        }
    }
}

fn here<'a>(own: &'static Own, windows: &'a Windows) -> Result<Here<'a>> {
    Ok(Here {
        rescuing: true,
        ..crate::here(own, windows)?
    })
}

fn check(own: &'static Own) -> Result<Found> {
    let windows = Windows::connect()?;
    let ours = here(own, &windows)?;
    install::check(&windows, &journal()?, own.piece, &ours, PATIENCE)
}

fn bring_back(own: &'static Own) -> Result<()> {
    let piece = own.piece;
    let windows = Windows::connect()?;
    // Windows forgets about the next try when the PC restarts. So until this is done, and this
    // service is removed, it also starts with Windows. Not being able to is no reason to stop here.
    let _ = windows.set_start(own.rescue, Start::Automatic);
    install::undo(&windows, &journal()?, piece, &here(own, &windows)?)?;
    // The crash may have left the clock wrong, for example, so Windows' own gets to work right away,
    // also if it normally waits to be asked. Unless it was switched off before we came.
    if windows.read(piece.service)?.start != Start::Disabled {
        windows.start(piece.service)?;
    }
    Ok(())
}
