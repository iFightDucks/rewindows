//! `rewindows status | off <piece> | undo <piece>`

use std::{env, path::PathBuf, process::ExitCode};

use rw_core::{
    Result, Settings, Start,
    journal::Journal,
    swap::{self, Piece, Services},
    windows::Windows,
};

const HELP: &str = "usage:
  rewindows status         show every piece and what was changed
  rewindows off <piece>    switch Windows' own version off
  rewindows undo <piece>   put Windows' own version back as it was";

/// Everything this version can switch off.
const PIECES: [Piece; 1] = [Piece {
    name: "time",
    service: "W32Time",
}];

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let result = match arguments[..] {
        ["status"] => status(),
        ["off", piece] => off(piece),
        ["undo", piece] => undo(piece),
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
    for piece in PIECES {
        let now = windows.read(piece.service)?;
        let line = describe(now, swap::saved(&journal, piece)?);
        println!("{} ({}): {line}", piece.name, piece.service);
    }
    Ok(())
}

fn off(name: &str) -> Result<()> {
    let piece = find(name)?;
    let windows = Windows::connect()?;
    windows.check_rights(piece.service)?;
    swap::off(&windows, &journal()?, piece)?;
    println!(
        "{} is off. To put it back: rewindows undo {name}",
        piece.service
    );
    Ok(())
}

fn undo(name: &str) -> Result<()> {
    let piece = find(name)?;
    let windows = Windows::connect()?;
    windows.check_rights(piece.service)?;
    if swap::undo(&windows, &journal()?, piece)? {
        let now = windows.read(piece.service)?;
        println!("{} is back: {now}", piece.service);
    } else {
        println!("nothing to undo");
    }
    Ok(())
}

fn find(name: &str) -> Result<Piece> {
    PIECES.into_iter().find(|p| p.name == name).ok_or_else(|| {
        let names = PIECES.map(|p| p.name).join(", ");
        format!("there is no piece called {name}. There is: {names}").into()
    })
}

/// In Program Files, because only administrators can write there. Any user can add files to
/// ProgramData, and could plant settings for an administrator's undo to follow.
fn journal() -> Result<Journal> {
    let base = env::var_os("ProgramFiles").ok_or("ProgramFiles is not set")?;
    Ok(Journal::new(
        &PathBuf::from(base).join("rewindows").join("journal"),
    ))
}

/// One line about a piece: what Windows says now, next to what we saved before changing it.
fn describe(now: Settings, saved: Option<Settings>) -> String {
    match saved {
        None => format!("not changed: {now}"),
        Some(before) if now.start == Start::Disabled && !now.running => {
            format!("off. Undo brings back: {before}")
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
            describe(manual, None),
            "not changed: manual start, not running"
        );
        assert_eq!(describe(OFF, None), "not changed: disabled, not running");
    }

    #[test]
    fn describes_what_undo_would_bring_back() {
        assert_eq!(
            describe(OFF, Some(DELAYED)),
            "off. Undo brings back: automatic start (delayed), running"
        );
    }

    /// After a crash halfway, or when a Windows update switched it back on.
    #[test]
    fn points_out_a_service_that_should_be_off_but_is_not() {
        let automatic = Settings {
            start: Start::Automatic,
            running: true,
        };
        assert_eq!(
            describe(automatic, Some(DELAYED)),
            "should be off, but is: automatic start, running. Undo brings back: automatic start (delayed), running"
        );
        let still_running = Settings {
            start: Start::Disabled,
            running: true,
        };
        assert!(describe(still_running, Some(DELAYED)).starts_with("should be off, but is: "));
    }
}
