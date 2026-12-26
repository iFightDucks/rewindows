//! `rewindows status | install <piece> | try <piece> | off <piece> | undo <piece>`

mod ours;
mod rescue;
mod unused;

use std::{env, fs, path::PathBuf, process::ExitCode};

use ours::{ALL, Here, Own, find};
use rw_core::{
    Result, Settings, Start, install,
    journal::Journal,
    log,
    swap::{self, Services},
    windows::Windows,
};
use unused::UNUSED;

const HELP: &str = "usage:
  rewindows status            show every piece and what was changed
  rewindows install <piece>   replace Windows' own version with ours
  rewindows try <piece>       run ours next to Windows' own, to compare them
  rewindows off <piece>       switch Windows' own version off
  rewindows undo <piece>      put Windows' own version back as it was

off and undo also take the name of a service that status lists as only for one thing.";

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let result = match arguments[..] {
        ["status"] => status(),
        ["install", piece] => install(piece),
        ["try", piece] => beside(piece),
        ["off", piece] => off(piece),
        ["undo", piece] => undo(piece),
        // Not in the help: Windows starts these. The first version only knew the clock.
        ["rescue"] => rescue::run("time"),
        ["rescue", piece] => rescue::run(piece),
        _ => {
            eprintln!("{HELP}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn status() -> Result<()> {
    let (windows, journal) = (Windows::connect()?, journal()?);
    for own in &ALL {
        let piece = own.piece;
        let line = describe(
            windows.read(piece.service)?,
            swap::saved(&journal, piece)?,
            here(own, &windows)?.running()?,
            own.beside,
        );
        println!("{} ({}): {line}", piece.name, piece.service);
    }
    println!("\nOnly for one thing, so they can go if you don't use it:");
    for unused in &UNUSED {
        let piece = unused.piece;
        // Not every PC has all of them.
        if windows.exists(piece.service)? {
            let (now, saved) = (windows.read(piece.service)?, swap::saved(&journal, piece)?);
            let line = describe(now, saved, None, false);
            println!("{}, for {}: {line}", piece.service, unused.only_for);
        }
    }
    Ok(())
}

fn install(name: &str) -> Result<()> {
    let own = find(name)?;
    let windows = Windows::connect()?;
    windows.check_rights(own.piece.service)?;
    install::install(&windows, &journal()?, own.piece, &here(own, &windows)?)?;
    println!(
        "Ours is running in the place of {}. To go back: rewindows undo {name}",
        own.piece.service
    );
    Ok(())
}

fn beside(name: &str) -> Result<()> {
    let own = find(name)?;
    if !own.beside {
        return Err(format!(
            "{name} can't run next to {}, because both would do the same work twice",
            own.windows_name
        )
        .into());
    }
    let windows = Windows::connect()?;
    windows.check_rights(own.piece.service)?;
    install::beside(&windows, &journal()?, own.piece, &here(own, &windows)?)?;
    println!(
        "Ours is running next to {}. To replace it: rewindows install {name}. To remove ours: rewindows undo {name}",
        own.piece.service
    );
    Ok(())
}

fn off(name: &str) -> Result<()> {
    let unused = unused::find(name);
    let piece = match unused {
        Some(unused) => unused.piece,
        None => known(name)?.piece,
    };
    let windows = Windows::connect()?;
    windows.check_rights(piece.service)?;
    swap::off(&windows, &journal()?, piece)?;
    if let Some(unused) = unused {
        println!(
            "Without {}, this is gone: {}",
            piece.service, unused.only_for
        );
    }
    println!(
        "{} is off. To put it back: rewindows undo {name}",
        piece.service
    );
    Ok(())
}

/// One of ours, for commands that take the services in `UNUSED` too.
fn known(name: &str) -> Result<&'static Own> {
    find(name).map_err(|e| format!("{e}, and the services that rewindows status lists").into())
}

fn undo(name: &str) -> Result<()> {
    let windows = Windows::connect()?;
    let (piece, undone) = if let Some(unused) = unused::find(name) {
        windows.check_rights(unused.piece.service)?;
        let undone = swap::undo(&windows, &journal()?, unused.piece)?;
        (unused.piece, undone)
    } else {
        let own = known(name)?;
        windows.check_rights(own.piece.service)?;
        let undone = install::undo(&windows, &journal()?, own.piece, &here(own, &windows)?)?;
        if !ours::others(&windows, own)? {
            log::unregister()?;
        }
        (own.piece, undone)
    };
    // Only goes if they are empty.
    let _ = fs::remove_dir(folder()?.join("journal"));
    let _ = fs::remove_dir(folder()?);
    if undone {
        let now = windows.read(piece.service)?;
        println!("{} is back: {now}", piece.service);
    } else {
        println!("nothing to undo");
    }
    Ok(())
}

fn here<'a>(own: &'static Own, windows: &'a Windows) -> Result<Here<'a>> {
    Ok(Here {
        own,
        windows,
        folder: folder()?,
        rescuing: false,
    })
}

/// In Program Files, because only administrators can write there. Any user can add files to
/// ProgramData, and could plant settings for an administrator's undo to follow.
fn folder() -> Result<PathBuf> {
    let base = env::var_os("ProgramFiles").ok_or("ProgramFiles is not set")?;
    Ok(PathBuf::from(base).join("rewindows"))
}

fn journal() -> Result<Journal> {
    Ok(Journal::new(&folder()?.join("journal")))
}

/// One line about a piece: what Windows says now, next to what we saved before changing it, and
/// whether ours is running if it is installed. Some of ours can run `beside` Windows' own.
fn describe(now: Settings, saved: Option<Settings>, ours: Option<bool>, beside: bool) -> String {
    match saved {
        None if ours == Some(true) && beside => {
            format!("still there: {now}. Ours runs next to it: undo removes it")
        }
        None if ours.is_some() => format!("back: {now}. Ours is still there: undo removes it"),
        None => format!("not changed: {now}"),
        Some(before) if now.start == Start::Disabled && !now.running => {
            let state = match ours {
                None => "off",
                Some(true) => "replaced by ours",
                Some(false) => "replaced by ours, but that is not running",
            };
            format!("{state}. Undo brings back: {before}")
        }
        Some(before) => format!("should be off, but is: {now}. Undo brings back: {before}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_core::Start;

    const OFF: Settings = Settings {
        start: Start::Disabled,
        running: false,
    };
    const DELAYED: Settings = Settings {
        start: Start::AutomaticDelayed,
        running: true,
    };

    #[test]
    fn describes_a_service_we_never_touched() {
        let manual = Settings {
            start: Start::Manual,
            running: false,
        };
        assert_eq!(
            describe(manual, None, None, false),
            "not changed: manual start, not running"
        );
        assert_eq!(
            describe(OFF, None, None, false),
            "not changed: disabled, not running"
        );
    }

    #[test]
    fn describes_what_undo_would_bring_back() {
        assert_eq!(
            describe(OFF, Some(DELAYED), None, false),
            "off. Undo brings back: automatic start (delayed), running"
        );
    }

    #[test]
    fn describes_a_piece_that_was_replaced() {
        assert_eq!(
            describe(OFF, Some(DELAYED), Some(true), false),
            "replaced by ours. Undo brings back: automatic start (delayed), running"
        );
        assert_eq!(
            describe(OFF, Some(DELAYED), Some(false), false),
            "replaced by ours, but that is not running. Undo brings back: automatic start (delayed), running"
        );
    }

    /// An undo that was cut short, for example.
    #[test]
    fn points_out_one_of_ours_that_should_be_gone() {
        let manual = Settings {
            start: Start::Manual,
            running: true,
        };
        assert_eq!(
            describe(manual, None, Some(false), false),
            "back: manual start, running. Ours is still there: undo removes it"
        );
    }

    #[test]
    fn describes_one_of_ours_that_runs_next_to_windows_own() {
        assert_eq!(
            describe(DELAYED, None, Some(true), true),
            "still there: automatic start (delayed), running. Ours runs next to it: undo removes it"
        );
        assert!(describe(DELAYED, None, Some(false), true).contains("Ours is still there"));
        assert!(describe(OFF, Some(DELAYED), Some(true), true).starts_with("replaced by ours."));
    }

    /// After a crash halfway, or when a Windows update switched it back on.
    #[test]
    fn points_out_a_service_that_should_be_off_but_is_not() {
        let automatic = Settings {
            start: Start::Automatic,
            running: true,
        };
        assert_eq!(
            describe(automatic, Some(DELAYED), None, false),
            "should be off, but is: automatic start, running. Undo brings back: automatic start (delayed), running"
        );
        let still_running = Settings {
            start: Start::Disabled,
            running: true,
        };
        assert!(
            describe(still_running, Some(DELAYED), None, false)
                .starts_with("should be off, but is: ")
        );
    }
}
