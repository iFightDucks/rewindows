//! Switching one of Windows' own services off, and undoing that.
//!
//! The order of the steps is what makes this safe: the old settings are on disk before
//! anything changes, and are only forgotten once Windows confirms they are back.

use crate::{
    Result, Settings, Start,
    journal::{Journal, Saved},
};

/// A part of Windows we can replace, and the service that does the job today.
#[derive(Debug, Clone, Copy)]
pub struct Piece {
    pub name: &'static str,
    pub service: &'static str,
}

/// What we need from Windows. Tests use a pretend one.
pub trait Services {
    fn read(&self, service: &str) -> Result<Settings>;
    fn set_start(&self, service: &str, start: Start) -> Result<()>;
    /// Returns once the service is running. Fine if it already was.
    fn start(&self, service: &str) -> Result<()>;
    /// Returns once the service has stopped. Fine if it already was.
    fn stop(&self, service: &str) -> Result<()>;
    /// Returns once every change so far is on the disk. Windows takes its time for that, and what
    /// isn't there yet is gone after a power cut.
    fn settle(&self) -> Result<()>;
}

/// Switches the piece's Windows service off. If that fails, everything is put back.
pub fn off(windows: &impl Services, journal: &Journal, piece: Piece) -> Result<()> {
    let settings = windows.read(piece.service)?;
    // Settings that are already saved are the real ones: a run that was cut short may have
    // changed what Windows reports now.
    if saved(journal, piece)?.is_none() {
        let service = piece.service.into();
        journal.save(piece.name, &Saved { service, settings })?;
    }
    let done = windows
        .set_start(piece.service, Start::Disabled)
        .and_then(|()| windows.stop(piece.service));
    if let Err(e) = done {
        return Err(match undo(windows, journal, piece) {
            Ok(_) => format!("{e}. Everything was put back").into(),
            Err(undo) => format!("{e}. Putting it back failed too: {undo}").into(),
        });
    }
    Ok(())
}

/// Puts the piece's Windows service back. Returns false if there was nothing to undo.
pub fn undo(windows: &impl Services, journal: &Journal, piece: Piece) -> Result<bool> {
    let Some(before) = saved(journal, piece)? else {
        return Ok(false);
    };
    windows.set_start(piece.service, before.start)?;
    // Windows never starts a disabled service, so one that was still running stays stopped.
    let run = before.running && before.start != Start::Disabled;
    if run {
        windows.start(piece.service)?;
    }
    let now = windows.read(piece.service)?;
    if now.start != before.start || (run && !now.running) {
        return Err(format!(
            "{} should be back to: {before}. It is: {now}",
            piece.service
        )
        .into());
    }
    // Only then the saved settings can go. After a power cut they may be all there is.
    windows.settle()?;
    journal.remove(piece.name)?;
    Ok(true)
}

/// Switches the piece's Windows service off again if Windows switched it back on by itself. Returns
/// false if there was nothing to do. The saved settings stay what they were.
pub fn keep_off(windows: &impl Services, journal: &Journal, piece: Piece) -> Result<bool> {
    let now = windows.read(piece.service)?;
    let is_off = now.start == Start::Disabled && !now.running;
    // Without saved settings it was put back, or we never switched it off.
    if is_off || saved(journal, piece)?.is_none() {
        return Ok(false);
    }
    windows.set_start(piece.service, Start::Disabled)?;
    windows.stop(piece.service)?;
    Ok(true)
}

/// The settings saved for this piece. The service to change always comes from our own list,
/// never from the file.
pub fn saved(journal: &Journal, piece: Piece) -> Result<Option<Settings>> {
    match journal.read(piece.name)? {
        Some(saved) if saved.service != piece.service => Err(format!(
            "the saved settings in {} belong to {}, not {}",
            journal.file(piece.name).display(),
            saved.service,
            piece.service
        )
        .into()),
        saved => Ok(saved.map(|saved| saved.settings)),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        fs,
        panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    };

    use super::*;
    use crate::{journal::Saved, testing::Folder};

    const CLOCK: Piece = Piece {
        name: "time",
        service: "W32Time",
    };

    /// Every state a service can be found in, except running while disabled (see its own test).
    const FOUND: [Settings; 7] = [
        found(Start::Automatic, true),
        found(Start::Automatic, false),
        found(Start::AutomaticDelayed, true),
        found(Start::AutomaticDelayed, false),
        found(Start::Manual, true),
        found(Start::Manual, false),
        found(Start::Disabled, false),
    ];
    const OFF: Settings = found(Start::Disabled, false);

    const fn found(start: Start, running: bool) -> Settings {
        Settings { start, running }
    }

    /// Stands in for Windows' service manager, and keeps its state when "the PC loses power".
    struct Pretend {
        settings: Cell<Settings>,
        on_disk: Cell<Settings>,
        steps_until_crash: Cell<Option<u32>>,
        stop_fails: Cell<bool>,
        start_fails: Cell<bool>,
        ignores_start_mode: Cell<bool>,
        disk_fails: Cell<bool>,
    }

    impl Pretend {
        fn new(settings: Settings) -> Self {
            Self {
                settings: Cell::new(settings),
                on_disk: Cell::new(settings),
                steps_until_crash: Cell::new(None),
                stop_fails: Cell::new(false),
                start_fails: Cell::new(false),
                ignores_start_mode: Cell::new(false),
                disk_fails: Cell::new(false),
            }
        }

        fn step(&self, service: &str) {
            assert_eq!(service, "W32Time", "touched another service");
            match self.steps_until_crash.get() {
                Some(0) => resume_unwind(Box::new("crash")),
                Some(n) => self.steps_until_crash.set(Some(n - 1)),
                None => {}
            }
        }

        /// The PC restarts with what was on the disk.
        fn lose_power(&self) {
            self.settings.set(found(self.on_disk.get().start, false));
        }

        /// Runs `work`, stopping it dead before its step number `crash`. True if it got to the end.
        fn crash_at(&self, crash: u32, work: impl FnOnce()) -> bool {
            self.steps_until_crash.set(Some(crash));
            let result = catch_unwind(AssertUnwindSafe(work));
            self.steps_until_crash.set(None);
            match result {
                Ok(()) => true,
                Err(e) if e.downcast_ref() == Some(&"crash") => false,
                Err(bug) => resume_unwind(bug),
            }
        }
    }

    impl Services for Pretend {
        fn read(&self, service: &str) -> Result<Settings> {
            self.step(service);
            Ok(self.settings.get())
        }

        fn set_start(&self, service: &str, start: Start) -> Result<()> {
            self.step(service);
            if !self.ignores_start_mode.get() {
                self.settings.set(found(start, self.settings.get().running));
            }
            Ok(())
        }

        fn start(&self, service: &str) -> Result<()> {
            self.step(service);
            if self.start_fails.get() {
                return Err("the service did not start".into());
            }
            if self.settings.get().start == Start::Disabled {
                return Err("Windows does not start disabled services".into());
            }
            self.settings.set(found(self.settings.get().start, true));
            Ok(())
        }

        fn stop(&self, service: &str) -> Result<()> {
            self.step(service);
            if self.stop_fails.get() {
                return Err("the service did not stop".into());
            }
            self.settings.set(found(self.settings.get().start, false));
            Ok(())
        }

        fn settle(&self) -> Result<()> {
            self.step("W32Time");
            if self.disk_fails.get() {
                return Err("the disk is full".into());
            }
            self.on_disk.set(self.settings.get());
            Ok(())
        }
    }

    #[test]
    fn off_stops_the_service_and_keeps_it_from_starting() {
        for before in FOUND {
            let folder = Folder::new("swap-off");
            let windows = Pretend::new(before);
            off(&windows, &Journal::new(&folder.0), CLOCK).unwrap();
            assert_eq!(windows.settings.get(), OFF, "from {before:?}");
        }
    }

    #[test]
    fn undo_puts_everything_back() {
        for before in FOUND {
            let folder = Folder::new("swap-undo");
            let (windows, journal) = (Pretend::new(before), Journal::new(&folder.0));
            off(&windows, &journal, CLOCK).unwrap();
            assert!(undo(&windows, &journal, CLOCK).unwrap());
            assert_eq!(windows.settings.get(), before);
            assert_eq!(journal.read("time").unwrap(), None);
        }
    }

    #[test]
    fn undo_without_off_changes_nothing() {
        let folder = Folder::new("swap-nothing");
        let before = found(Start::Manual, false);
        let windows = Pretend::new(before);
        assert!(!undo(&windows, &Journal::new(&folder.0), CLOCK).unwrap());
        assert_eq!(windows.settings.get(), before);
    }

    #[test]
    fn off_twice_still_remembers_the_first_settings() {
        let folder = Folder::new("swap-twice");
        let before = found(Start::AutomaticDelayed, true);
        let (windows, journal) = (Pretend::new(before), Journal::new(&folder.0));
        off(&windows, &journal, CLOCK).unwrap();
        off(&windows, &journal, CLOCK).unwrap();
        undo(&windows, &journal, CLOCK).unwrap();
        assert_eq!(windows.settings.get(), before);
    }

    #[test]
    fn a_service_that_windows_switched_back_on_goes_off_again() {
        let back_on = [
            found(Start::AutomaticDelayed, false),
            found(Start::Automatic, true),
            found(Start::Disabled, true),
        ];
        for now in back_on {
            let folder = Folder::new("swap-back-on");
            let before = found(Start::Manual, false);
            let (windows, journal) = (Pretend::new(before), Journal::new(&folder.0));
            off(&windows, &journal, CLOCK).unwrap();
            windows.settings.set(now);
            assert!(keep_off(&windows, &journal, CLOCK).unwrap(), "{now:?}");
            assert_eq!(windows.settings.get(), OFF, "{now:?}");
            assert!(!keep_off(&windows, &journal, CLOCK).unwrap());
            undo(&windows, &journal, CLOCK).unwrap();
            assert_eq!(windows.settings.get(), before, "{now:?}");
        }
    }

    /// After an undo, or when it was never ours to switch off.
    #[test]
    fn a_service_without_saved_settings_is_never_switched_off() {
        for before in FOUND {
            let folder = Folder::new("swap-not-ours");
            let windows = Pretend::new(before);
            assert!(!keep_off(&windows, &Journal::new(&folder.0), CLOCK).unwrap());
            assert_eq!(windows.settings.get(), before);
        }
    }

    /// Ours is still running then, so this must not bring Windows' own back as `off` does.
    #[test]
    fn a_service_that_will_not_stop_still_cannot_start_again() {
        let folder = Folder::new("swap-stays-on");
        let before = found(Start::Manual, false);
        let (windows, journal) = (Pretend::new(before), Journal::new(&folder.0));
        off(&windows, &journal, CLOCK).unwrap();
        windows.settings.set(found(Start::Automatic, true));
        windows.stop_fails.set(true);
        assert!(keep_off(&windows, &journal, CLOCK).is_err());
        assert_eq!(windows.settings.get().start, Start::Disabled);
        assert!(journal.read("time").unwrap().is_some());
    }

    #[test]
    fn a_service_that_refuses_to_stop_is_left_as_it_was() {
        let folder = Folder::new("swap-refuses");
        let before = found(Start::Automatic, true);
        let (windows, journal) = (Pretend::new(before), Journal::new(&folder.0));
        windows.stop_fails.set(true);
        let error = off(&windows, &journal, CLOCK).unwrap_err().to_string();
        assert!(error.contains("did not stop"), "{error}");
        assert_eq!(windows.settings.get(), before);
        assert_eq!(journal.read("time").unwrap(), None);
    }

    #[test]
    fn an_undo_that_fails_can_be_tried_again() {
        let folder = Folder::new("swap-again");
        let before = found(Start::Manual, true);
        let (windows, journal) = (Pretend::new(before), Journal::new(&folder.0));
        off(&windows, &journal, CLOCK).unwrap();
        windows.start_fails.set(true);
        assert!(undo(&windows, &journal, CLOCK).is_err());
        windows.start_fails.set(false);
        assert!(undo(&windows, &journal, CLOCK).unwrap());
        assert_eq!(windows.settings.get(), before);
    }

    #[test]
    fn undo_checks_that_windows_really_changed_back() {
        let folder = Folder::new("swap-ignored");
        let (windows, journal) = (
            Pretend::new(found(Start::Manual, false)),
            Journal::new(&folder.0),
        );
        off(&windows, &journal, CLOCK).unwrap();
        windows.ignores_start_mode.set(true);
        assert!(undo(&windows, &journal, CLOCK).is_err());
        assert!(journal.read("time").unwrap().is_some());
    }

    #[test]
    fn undo_keeps_the_saved_settings_until_windows_has_written_its_own() {
        let folder = Folder::new("swap-disk");
        let before = found(Start::Manual, true);
        let (windows, journal) = (Pretend::new(before), Journal::new(&folder.0));
        off(&windows, &journal, CLOCK).unwrap();
        windows.disk_fails.set(true);
        assert!(undo(&windows, &journal, CLOCK).is_err());
        assert_eq!(windows.settings.get(), before);
        assert!(journal.read("time").unwrap().is_some());
    }

    /// Windows can't start a disabled service, so it comes back the way a restart would leave it.
    #[test]
    fn a_disabled_service_that_was_still_running_comes_back_disabled() {
        let folder = Folder::new("swap-disabled");
        let windows = Pretend::new(found(Start::Disabled, true));
        let journal = Journal::new(&folder.0);
        off(&windows, &journal, CLOCK).unwrap();
        assert!(undo(&windows, &journal, CLOCK).unwrap());
        assert_eq!(windows.settings.get(), found(Start::Disabled, false));
        assert_eq!(journal.read("time").unwrap(), None);
    }

    #[test]
    fn damaged_saved_settings_stop_everything_and_are_kept() {
        let folder = Folder::new("swap-damaged");
        let before = found(Start::Manual, true);
        let (windows, journal) = (Pretend::new(before), Journal::new(&folder.0));
        fs::write(journal.file("time"), "service=W32Time\nstart=man").unwrap();
        assert!(off(&windows, &journal, CLOCK).is_err());
        assert!(undo(&windows, &journal, CLOCK).is_err());
        assert_eq!(windows.settings.get(), before);
        assert!(journal.file("time").exists());
    }

    /// The file is only data: it must never decide which service gets changed.
    #[test]
    fn settings_saved_for_another_service_are_refused() {
        let folder = Folder::new("swap-other");
        let before = found(Start::Manual, true);
        let (windows, journal) = (Pretend::new(before), Journal::new(&folder.0));
        let saved = Saved {
            service: "WinDefend".into(),
            settings: OFF,
        };
        journal.save("time", &saved).unwrap();
        assert!(off(&windows, &journal, CLOCK).is_err());
        assert!(undo(&windows, &journal, CLOCK).is_err());
        assert_eq!(windows.settings.get(), before);
    }

    /// Off is cut short at every step, then undo is cut short at every step, then undo runs once more.
    #[test]
    fn undo_works_after_a_crash_at_any_step() {
        for before in FOUND {
            let mut crashes = 0;
            for first in 0.. {
                let mut off_finished = false;
                for second in 0.. {
                    let folder = Folder::new("swap-crash");
                    let (windows, journal) = (Pretend::new(before), Journal::new(&folder.0));
                    off_finished =
                        windows.crash_at(first, || off(&windows, &journal, CLOCK).unwrap());
                    let undo_finished = windows.crash_at(second, || {
                        undo(&windows, &journal, CLOCK).unwrap();
                    });
                    undo(&windows, &journal, CLOCK).unwrap();
                    let place = format!("{before:?}, off cut at {first}, undo cut at {second}");
                    assert_eq!(windows.settings.get(), before, "{place}");
                    assert_eq!(journal.read("time").unwrap(), None, "{place}");
                    crashes += u32::from(!off_finished) + u32::from(!undo_finished);
                    if undo_finished {
                        break;
                    }
                }
                if off_finished {
                    break;
                }
            }
            assert!(crashes >= 4, "only {crashes} crashes were tried");
        }
    }

    /// The other tests keep every change after a crash. Here the changes that Windows didn't write to
    /// the disk yet are lost, but ours to the saved settings are not.
    #[test]
    fn undo_works_after_a_power_cut_that_loses_changes() {
        for before in FOUND {
            for cut in 0.. {
                let folder = Folder::new("swap-lost");
                let (windows, journal) = (Pretend::new(before), Journal::new(&folder.0));
                off(&windows, &journal, CLOCK).unwrap();
                // Off was long ago.
                windows.settle().unwrap();
                let finished = windows.crash_at(cut, || {
                    undo(&windows, &journal, CLOCK).unwrap();
                });
                windows.lose_power();
                undo(&windows, &journal, CLOCK).unwrap();
                let now = windows.settings.get();
                assert_eq!(now.start, before.start, "{before:?}, cut at {cut}");
                if finished {
                    break;
                }
            }
        }
    }

    #[test]
    fn off_can_be_finished_after_a_crash_and_still_undone() {
        for before in FOUND {
            for crash in 0.. {
                let folder = Folder::new("swap-resume");
                let (windows, journal) = (Pretend::new(before), Journal::new(&folder.0));
                let finished = windows.crash_at(crash, || off(&windows, &journal, CLOCK).unwrap());
                off(&windows, &journal, CLOCK).unwrap();
                assert_eq!(windows.settings.get(), OFF, "{before:?}, cut at {crash}");
                undo(&windows, &journal, CLOCK).unwrap();
                assert_eq!(windows.settings.get(), before, "{before:?}, cut at {crash}");
                if finished {
                    break;
                }
            }
        }
    }
}
