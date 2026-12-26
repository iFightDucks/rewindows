//! The clock service: asks the time servers, corrects the clock, waits, and starts over.
//! `rewindows install time` puts it in place. Started by hand it only explains that.

use std::{
    ffi::OsString,
    io,
    process::ExitCode,
    sync::{
        atomic::Ordering,
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

use rw_core::{Result, Start, log, swap::Services, windows::Windows};
use rw_time::{
    RESCUE, SERVICE, WINDOWS_OWN,
    agree::agree,
    ask::{SERVERS, Servers},
    clock,
    steer::Steering,
};
use windows_service::{
    define_windows_service,
    service::{
        PowerEventParam, ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState,
        ServiceStatus, ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
};

/// After this many rounds without agreement, about a minute, it's worth a note.
const WORTH_A_NOTE: u32 = 3;

enum Event {
    Stop,
    Woke,
}

define_windows_service!(ffi_service_main, service_main);

fn main() -> ExitCode {
    match service_dispatcher::start(SERVICE, ffi_service_main) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Windows starts this one. To put it in place: rewindows install time");
            ExitCode::from(2)
        }
    }
}

fn service_main(_arguments: Vec<OsString>) {
    if let Err(e) = serve() {
        log::warn(&format!("The clock service couldn't talk to Windows: {e}"));
    }
}

fn serve() -> windows_service::Result<()> {
    let (send, events) = mpsc::channel();
    let servers = Servers::new(SERVERS);
    let stop = servers.stop.clone();
    let handle = service_control_handler::register(SERVICE, move |control| {
        let event = match control {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                stop.store(true, Ordering::Relaxed);
                Event::Stop
            }
            ServiceControl::PowerEvent(PowerEventParam::ResumeAutomatic) => Event::Woke,
            ServiceControl::PowerEvent(_) | ServiceControl::Interrogate => {
                return ServiceControlHandlerResult::NoError;
            }
            _ => return ServiceControlHandlerResult::NotImplemented,
        };
        let _ = send.send(event);
        ServiceControlHandlerResult::NoError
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

    let result = match clock::unlock() {
        Ok(()) => {
            let accepted = ServiceControlAccept::STOP
                | ServiceControlAccept::SHUTDOWN
                | ServiceControlAccept::POWER_EVENT;
            report(ServiceState::Running, accepted, 0)?;
            keep_time(&events, servers)
        }
        Err(e) => Err(e),
    };
    // The clock would otherwise keep the last speed we gave it.
    let result = result.and(clock::release());
    let code = match &result {
        Ok(()) => 0,
        Err(e) => {
            log::warn(&format!("The clock can't be changed: {e}"));
            e.raw_os_error().unwrap_or(1) as u32
        }
    };
    report(ServiceState::Stopped, ServiceControlAccept::empty(), code)
}

/// Two services correcting the same clock would work against each other, and Windows sometimes
/// switches its own back on.
fn stay_alone() -> Result<()> {
    let windows = Windows::connect()?;
    let theirs = windows.read(WINDOWS_OWN)?;
    if theirs.start != Start::Disabled || theirs.running {
        windows.call(RESCUE)?;
    }
    Ok(())
}

/// Runs until Windows says stop.
fn keep_time(events: &Receiver<Event>, mut servers: Servers) -> io::Result<()> {
    let start = Instant::now();
    let mut steering = Steering::default();
    let mut silent = 0;
    let mut told = false;
    loop {
        if let Err(e) = stay_alone()
            && !told
        {
            told = true;
            log::warn(&format!("Can't check that Windows Time is still off: {e}"));
        }
        // Ends the last correction, or one that a crash left behind.
        clock::run_faster(steering.coast(start.elapsed()))?;
        let answers = servers.ask(start.elapsed());
        if servers.stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let agreed = agree(&answers);
        let plan = steering.plan(agreed, start.elapsed());
        if let Some(by) = plan.set {
            clock::set(by)?;
            let direction = if by < 0 { "ahead" } else { "behind" };
            let seconds = by.unsigned_abs() as f64 / 1e9;
            log::info(&format!(
                "The clock was {seconds:.3} seconds {direction}, and was set."
            ));
        }
        clock::run_faster(plan.speed)?;

        if agreed.is_none() {
            silent += 1;
            if silent == WORTH_A_NOTE {
                log::warn(&format!(
                    "The time servers don't agree or can't be reached: {} of {} answered. The clock runs on by itself.",
                    answers.len(),
                    SERVERS.len()
                ));
            }
        } else {
            if silent >= WORTH_A_NOTE {
                log::info("The time servers agree again.");
            }
            silent = 0;
        }
        match events.recv_timeout(plan.wait) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Event::Woke) => steering.slept(),
            Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}
