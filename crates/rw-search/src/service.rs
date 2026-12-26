//! What Windows' service manager starts.

use std::{
    env,
    ffi::OsString,
    io,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

use rw_core::{Result, journal::Journal, log, swap, windows::Windows};
use rw_search::{
    PIECE, SERVICE,
    quiet::{self, Quiet},
    session::{self, Together},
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

use crate::{BETWEEN_TRIES, begin};

/// Reading a slow drive with millions of files, right after the PC started
const LONGEST_START: Duration = Duration::from_secs(120);
const BETWEEN_LOOKS: Duration = Duration::from_secs(300);

enum Event {
    Stop,
    Failed(io::Error),
}

define_windows_service!(ffi_service_main, service_main);

pub fn run() -> io::Result<()> {
    service_dispatcher::start(SERVICE, ffi_service_main).map_err(|_| {
        io::Error::other("Windows starts this one. To put it in place: rewindows install search")
    })
}

fn service_main(_arguments: Vec<OsString>) {
    if let Err(e) = serve() {
        log::warn(&format!("File search couldn't talk to Windows: {e}"));
    }
}

fn serve() -> windows_service::Result<()> {
    let (send, events) = mpsc::channel();
    let (somebody_came, sessions) = mpsc::channel();
    let stop = send.clone();
    let handle = service_control_handler::register(SERVICE, move |control| {
        match control {
            ServiceControl::Stop | ServiceControl::Shutdown => drop(stop.send(Event::Stop)),
            ServiceControl::SessionChange(_) => drop(somebody_came.send(())),
            ServiceControl::Interrogate => {}
            _ => return ServiceControlHandlerResult::NotImplemented,
        }
        ServiceControlHandlerResult::NoError
    })?;
    let report = |current_state, controls_accepted, code, wait_hint| {
        handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state,
            controls_accepted,
            exit_code: ServiceExitCode::Win32(code),
            checkpoint: 0,
            wait_hint,
            process_id: None,
        })
    };
    let nothing = ServiceControlAccept::empty();
    report(ServiceState::StartPending, nothing, 0, LONGEST_START)?;

    let failure = match start(&send, sessions) {
        Ok(()) => {
            let accepted = ServiceControlAccept::STOP
                | ServiceControlAccept::SHUTDOWN
                | ServiceControlAccept::SESSION_CHANGE;
            report(ServiceState::Running, accepted, 0, Duration::ZERO)?;
            match events.recv() {
                Ok(Event::Failed(e)) => Some(e),
                Ok(Event::Stop) | Err(_) => None,
            }
        }
        Err(e) => Some(e),
    };
    let code = failure.map_or(0, |e| {
        log::warn(&format!("File search has to start again: {e}"));
        e.raw_os_error().unwrap_or(1) as u32
    });
    // An error makes Windows start this again.
    report(ServiceState::Stopped, nothing, code, Duration::ZERO)
}

/// Returns once questions are answered.
fn start(events: &Sender<Event>, sessions: Receiver<()>) -> io::Result<()> {
    let account = env::args().nth(2).unwrap_or_default();
    let drive = env::var("SystemDrive").map_err(io::Error::other)?;
    let quiet = Quiet::default();
    let failed = events.clone();
    begin(&drive, &account, &quiet, log::warn, move |e| {
        drop(failed.send(Event::Failed(e)));
    })?;
    let failed = events.clone();
    thread::spawn(move || {
        if let Err(e) = keep_window(&account, &sessions) {
            let _ = failed.send(Event::Failed(e));
        }
    });
    thread::spawn(move || look_after(&quiet));
    Ok(())
}

/// Keeps the part that answers launchers running for as long as its user is logged in.
fn keep_window(account: &str, sessions: &Receiver<()>) -> io::Result<()> {
    let together = Together::new()?;
    let program = env::current_exe()?;
    let mut told = false;
    loop {
        match session::logged_in(account)? {
            Some(token) => {
                match together.start(&token, &program, "window") {
                    Ok(window) => window.wait(),
                    // They may be logging out right now.
                    Err(e) if !told => {
                        told = true;
                        log::warn(&format!("Launchers can't be answered yet: {e}"));
                    }
                    Err(_) => {}
                }
                thread::sleep(BETWEEN_TRIES);
            }
            // Until somebody logs in
            None => sessions.recv().map_err(io::Error::other)?,
        }
    }
}

/// The small things that need doing now and then.
fn look_after(quiet: &Quiet) {
    let (mut was_quiet, mut told) = (false, false);
    loop {
        match stay_alone() {
            Ok(true) => log::info("Windows had switched Windows Search back on. It is off again."),
            Err(e) if !told => {
                told = true;
                log::warn(&format!(
                    "Can't check that Windows Search is still off: {e}"
                ));
            }
            _ => {}
        }
        thread::sleep(BETWEEN_LOOKS);
        if quiet.just_began(&mut was_quiet) {
            // Without it the memory just stays in use.
            let _ = quiet::give_back();
        }
    }
}

/// Windows sometimes switches its own back on. Does nothing if we only run next to it.
fn stay_alone() -> Result<bool> {
    let journal = Journal::new(&env::current_exe()?.with_file_name("journal"));
    swap::keep_off(&Windows::connect()?, &journal, PIECE)
}
