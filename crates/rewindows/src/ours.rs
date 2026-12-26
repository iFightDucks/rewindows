//! Our own services: what each of them needs to be installed, and how to take it away again.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use rw_core::{
    Result, Start,
    install::{Ours, State},
    log,
    swap::{Piece, Services},
    windows::{New, Windows},
};
use windows_service::service::{ServiceAction, ServiceActionType};

/// Everything this version can replace.
pub const ALL: [Own; 2] = [CLOCK, SEARCH];

const CLOCK: Own = Own {
    piece: Piece {
        name: "time",
        service: rw_time::WINDOWS_OWN,
    },
    service: rw_time::SERVICE,
    rescue: rw_time::RESCUE,
    // Windows' usual rules for a service, plus one: the account the clock service runs under may see
    // and start it, and nothing more.
    rescue_rules: Some(
        "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)\
         (A;;CCLCSWLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)(A;;LCRP;;;LS)",
    ),
    program: "rw-time.exe",
    title: "rewindows time",
    description: "Keeps this PC's clock right, in the place of Windows Time.",
    account: Some(r"NT AUTHORITY\LocalService"),
    rights: &["SeSystemtimePrivilege"],
    arguments: || Ok(vec!["run".into()]),
    // After a crash, the clock still has the last speed it was given.
    let_go: || {
        rw_time::clock::unlock()?;
        Ok(rw_time::clock::release()?)
    },
    // They would both correct the same clock.
    beside: false,
    name: "clock",
    windows_name: "Windows Time",
};

const SEARCH: Own = Own {
    piece: rw_search::PIECE,
    service: rw_search::SERVICE,
    rescue: rw_search::RESCUE,
    rescue_rules: None,
    program: "rw-search.exe",
    title: "rewindows search",
    description: "Finds files by name for launchers, in the place of Windows Search.",
    // Only the system may read a whole drive.
    account: None,
    // What it takes to start the part that answers launchers, as the user who is logged in.
    rights: &[
        "SeTcbPrivilege",
        "SeAssignPrimaryTokenPrivilege",
        "SeIncreaseQuotaPrivilege",
        "SeChangeNotifyPrivilege",
    ],
    // Whoever installs it is the one who may search.
    arguments: || Ok(vec!["run".into(), rw_search::pipe::own_account()?]),
    let_go: || Ok(()),
    beside: true,
    name: "file search",
    windows_name: "Windows Search",
};

/// A service of ours, and the one of Windows it takes the place of.
pub struct Own {
    pub piece: Piece,
    pub service: &'static str,
    /// The service that takes it away again when it keeps crashing.
    pub rescue: &'static str,
    /// Who may start that one, if that isn't what Windows makes of it.
    rescue_rules: Option<&'static str>,
    program: &'static str,
    title: &'static str,
    description: &'static str,
    /// `None` is the system itself.
    account: Option<&'static str>,
    rights: &'static [&'static str],
    arguments: fn() -> Result<Vec<String>>,
    /// Gives back what it had taken over, once it has stopped.
    let_go: fn() -> Result<()>,
    /// Whether it can run next to Windows' own.
    pub beside: bool,
    /// What notes call it, as in "the Rust clock".
    pub name: &'static str,
    pub windows_name: &'static str,
}

pub fn find(name: &str) -> Result<&'static Own> {
    ALL.iter().find(|o| o.piece.name == name).ok_or_else(|| {
        let names = ALL.each_ref().map(|o| o.piece.name).join(", ");
        format!("there is no piece called {name}. There is: {names}").into()
    })
}

const RESCUER: &str = "rewindows.exe";

/// One of ours, on this PC.
pub struct Here<'a> {
    pub own: &'static Own,
    pub windows: &'a Windows,
    /// Only administrators can write there, so nobody else can swap the programs.
    pub folder: PathBuf,
    /// Whether this is the rescue service itself.
    pub rescuing: bool,
}

impl Here<'_> {
    /// Whether it runs, or `None` if it isn't installed.
    pub fn running(&self) -> Result<Option<bool>> {
        if !self.windows.exists(self.own.service)? {
            return Ok(None);
        }
        Ok(Some(self.windows.read(self.own.service)?.running))
    }
}

/// Whether any of ours is installed, except this one.
pub fn others(windows: &Windows, own: &Own) -> Result<bool> {
    for other in ALL.iter().filter(|o| o.service != own.service) {
        if windows.exists(other.service)? || windows.exists(other.rescue)? {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Ours for Here<'_> {
    fn add(&self) -> Result<()> {
        let own = self.own;
        fs::create_dir_all(&self.folder)?;
        let from = env::current_exe()?;
        copy(
            &from.with_file_name(own.program),
            &self.folder.join(own.program),
        )?;
        copy(&from, &self.folder.join(RESCUER))?;
        log::register()?;

        let again = |delay| ServiceAction {
            action_type: ServiceActionType::Restart,
            delay: Duration::from_secs(delay),
        };
        // Windows runs the command for a crashed service with that service's own few rights, which may
        // not be enough to undo anything, and only once. So the command only starts this one, which
        // has the rights, tries again if it has to, and never touches the network.
        self.windows.create(&New {
            name: own.rescue,
            title: &format!("{} rescue", own.title),
            description: "Puts Windows' own service back when one of ours keeps crashing, and keeps it off until then.",
            program: self.folder.join(RESCUER),
            arguments: &["rescue", own.piece.name],
            account: None,
            automatic: false,
            rights: &[],
            after_crash: vec![again(60)],
            command: None,
        })?;
        if let Some(rules) = own.rescue_rules {
            self.windows.set_rules(own.rescue, rules)?;
        }

        let windows = env::var("SystemRoot")?;
        let arguments = (own.arguments)()?;
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        self.windows.create(&New {
            name: own.service,
            title: own.title,
            description: own.description,
            program: self.folder.join(own.program),
            arguments: &arguments,
            account: own.account,
            automatic: true,
            rights: own.rights,
            after_crash: vec![
                again(5),
                again(5),
                ServiceAction {
                    action_type: ServiceActionType::RunCommand,
                    delay: Duration::ZERO,
                },
            ],
            command: Some(format!(r"{windows}\System32\sc.exe start {}", own.rescue).into()),
        })
    }

    fn start(&self) -> Result<()> {
        self.windows.start(self.own.service)
    }

    fn state(&self) -> Result<State> {
        self.windows.state(self.own.service)
    }

    fn stop(&self) -> Result<()> {
        let own = self.own;
        if self.windows.exists(own.service)? {
            // First, because Windows may be about to start it again after a crash.
            self.windows.set_start(own.service, Start::Disabled)?;
            self.windows.stop(own.service)?;
            (own.let_go)()?;
        }
        // Nothing can ask for it any more, but it may still be busy with Windows' own service.
        if !self.rescuing {
            self.windows.wait_for(own.rescue)?;
        }
        Ok(())
    }

    fn remove(&self) -> Result<bool> {
        let own = self.own;
        let mut removed = self.windows.delete(own.service)?;
        removed |= self.windows.delete(own.rescue)?;
        removed |= delete(&self.folder.join(own.program))?;
        if !others(self.windows, own)? {
            removed |= delete(&self.folder.join(RESCUER))?;
        }
        Ok(removed)
    }
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    if from == to {
        return Ok(());
    }
    match fs::copy(from, to) {
        Ok(_) => Ok(()),
        Err(e) => Err(format!("copying {} to {}: {e}", from.display(), to.display()).into()),
    }
}

/// Returns false if there was nothing to delete. The program that is running right now stays: Windows
/// doesn't let a program delete itself, and it does nothing without the service.
fn delete(file: &Path) -> Result<bool> {
    if env::current_exe()? == file {
        return Ok(false);
    }
    // A service that just stopped can hold on to its file for a moment.
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        match fs::remove_file(file) {
            Ok(()) => return Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) if Instant::now() > end => {
                return Err(format!("deleting {}: {e}", file.display()).into());
            }
            Err(_) => thread::sleep(Duration::from_millis(100)),
        }
    }
}
