//! Putting a service of ours in the place of one of Windows' own, and undoing that.

use std::{
    error::Error,
    thread,
    time::{Duration, Instant},
};

use crate::{
    Result,
    journal::Journal,
    swap::{self, Piece, Services},
};

/// How our own service is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    /// Somebody stopped it, or the PC is shutting down.
    Stopped,
    /// It crashed, never started or isn't there.
    Failed,
}

/// What `check` found.
#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    /// Windows had switched its own service back on. It is off again.
    pub back_on: bool,
    /// Ours has crashed and Windows isn't starting it again, so it's time to undo.
    pub failed: bool,
}

/// Our own service for a piece. Tests use a pretend one.
pub trait Ours {
    /// Puts everything in place, ready to start.
    fn add(&self) -> Result<()>;
    /// Returns once it is running.
    fn start(&self) -> Result<()>;
    fn state(&self) -> Result<State>;
    /// Stops it, and gives back what it had taken over. Fine if it isn't there.
    fn stop(&self) -> Result<()>;
    /// Removes everything `add` put in place. Returns false if there was nothing.
    fn remove(&self) -> Result<bool>;
}

/// Replaces Windows' own service with ours. If any of it fails, everything is put back.
pub fn install(
    windows: &impl Services,
    journal: &Journal,
    piece: Piece,
    ours: &impl Ours,
) -> Result<()> {
    let swap = || {
        // An older version of ours may still be there.
        ours.stop()?;
        ours.remove()?;
        ours.add()?;
        swap::off(windows, journal, piece)?;
        ours.start()
    };
    swap().map_err(|e| put_back(e, windows, journal, piece, ours))
}

/// Runs ours next to Windows' own, to compare them. If ours had taken its place, it comes back first.
/// If any of it fails, ours is removed again. `undo` ends it.
pub fn beside(
    windows: &impl Services,
    journal: &Journal,
    piece: Piece,
    ours: &impl Ours,
) -> Result<()> {
    let run = || {
        undo(windows, journal, piece, ours)?;
        ours.add()?;
        ours.start()
    };
    run().map_err(|e| put_back(e, windows, journal, piece, ours))
}

fn put_back(
    error: Box<dyn Error>,
    windows: &impl Services,
    journal: &Journal,
    piece: Piece,
    ours: &impl Ours,
) -> Box<dyn Error> {
    match undo(windows, journal, piece, ours) {
        Ok(_) => format!("{error}. Everything was put back").into(),
        Err(undo) => format!("{error}. Putting it back failed too: {undo}").into(),
    }
}

/// Puts Windows' own service back and removes ours. Returns false if there was nothing to undo.
/// Windows' own comes first: trouble with ours never keeps it away.
pub fn undo(
    windows: &impl Services,
    journal: &Journal,
    piece: Piece,
    ours: &impl Ours,
) -> Result<bool> {
    let stopped = ours.stop();
    let back = swap::undo(windows, journal, piece)?;
    stopped?;
    Ok(ours.remove()? || back)
}

/// Finds out what is wrong, and does what can be done while ours keeps running. Windows starts it
/// again after most crashes, so ours gets `patience` to come back.
pub fn check(
    windows: &impl Services,
    journal: &Journal,
    piece: Piece,
    ours: &impl Ours,
    patience: Duration,
) -> Result<Found> {
    let mut state = ours.state()?;
    let mut back_on = false;
    if state == State::Running {
        back_on = swap::keep_off(windows, journal, piece)?;
        // Windows can't ask for help after a crash while this is busy, so look for one here.
        let end = Instant::now() + patience;
        state = ours.state()?;
        while state == State::Failed && Instant::now() < end {
            thread::sleep(Duration::from_millis(100));
            state = ours.state()?;
        }
    }
    Ok(Found {
        back_on,
        failed: state == State::Failed,
    })
}

#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    };

    use super::*;
    use crate::{Settings, Start, testing::Folder};

    const CLOCK: Piece = Piece {
        name: "time",
        service: "W32Time",
    };
    const BEFORE: Settings = Settings {
        start: Start::Manual,
        running: true,
    };
    const OFF: Settings = Settings {
        start: Start::Disabled,
        running: false,
    };

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Our {
        Missing,
        Stopped,
        Running,
        Crashed,
    }

    #[derive(Clone, Copy)]
    enum Trouble {
        /// This step gives an error.
        Error(usize),
        /// The power goes out before this step.
        PowerCut(usize),
        /// Every step with this name gives an error.
        Always(&'static str),
    }

    /// Both services at once, so the order between them can be checked.
    struct Pretend {
        windows: Cell<Settings>,
        ours: Cell<Our>,
        steps: RefCell<Vec<&'static str>>,
        trouble: Cell<Option<Trouble>>,
        /// Ours crashes as soon as Windows' own is stopped, and comes back when it is looked at this often.
        crash: Cell<Option<u32>>,
    }

    impl Pretend {
        fn new() -> Self {
            Self {
                windows: Cell::new(BEFORE),
                ours: Cell::new(Our::Missing),
                steps: RefCell::default(),
                trouble: Cell::new(None),
                crash: Cell::new(None),
            }
        }

        fn step(&self, name: &'static str) -> Result<()> {
            let number = self.steps.borrow().len();
            self.steps.borrow_mut().push(name);
            match self.trouble.get() {
                Some(Trouble::Error(n)) if n == number => Err("trouble".into()),
                Some(Trouble::Always(bad)) if bad == name => Err("trouble".into()),
                Some(Trouble::PowerCut(n)) if n == number => resume_unwind(Box::new("cut")),
                _ => Ok(()),
            }
        }

        fn now(&self) -> (Settings, Our) {
            (self.windows.get(), self.ours.get())
        }

        /// Forgets the steps so far, and causes this trouble from now on.
        fn then(&self, trouble: Option<Trouble>) {
            self.steps.borrow_mut().clear();
            self.trouble.set(trouble);
        }
    }

    impl Services for Pretend {
        fn read(&self, _: &str) -> Result<Settings> {
            self.step("read Windows'")?;
            Ok(self.windows.get())
        }
        fn set_start(&self, _: &str, start: Start) -> Result<()> {
            self.step("set Windows'")?;
            let running = self.windows.get().running;
            self.windows.set(Settings { start, running });
            Ok(())
        }
        fn start(&self, _: &str) -> Result<()> {
            self.step("start Windows'")?;
            let start = self.windows.get().start;
            self.windows.set(Settings {
                start,
                running: true,
            });
            Ok(())
        }
        fn stop(&self, _: &str) -> Result<()> {
            self.step("stop Windows'")?;
            let start = self.windows.get().start;
            self.windows.set(Settings {
                start,
                running: false,
            });
            if self.crash.get().is_some() {
                self.ours.set(Our::Crashed);
            }
            Ok(())
        }
        fn settle(&self) -> Result<()> {
            self.step("write to disk")
        }
    }

    impl Ours for Pretend {
        fn add(&self) -> Result<()> {
            self.step("add ours")?;
            assert_eq!(self.ours.get(), Our::Missing, "added twice");
            self.ours.set(Our::Stopped);
            Ok(())
        }
        fn start(&self) -> Result<()> {
            self.step("start ours")?;
            assert_eq!(self.ours.get(), Our::Stopped);
            self.ours.set(Our::Running);
            Ok(())
        }
        fn state(&self) -> Result<State> {
            self.step("look at ours")?;
            match self.crash.get() {
                Some(1) => {
                    self.crash.set(None);
                    self.ours.set(Our::Running);
                }
                Some(times) if self.ours.get() == Our::Crashed => self.crash.set(Some(times - 1)),
                _ => {}
            }
            Ok(match self.ours.get() {
                Our::Running => State::Running,
                Our::Stopped => State::Stopped,
                Our::Missing | Our::Crashed => State::Failed,
            })
        }
        fn stop(&self) -> Result<()> {
            self.step("stop ours")?;
            if self.ours.get() == Our::Running {
                self.ours.set(Our::Stopped);
            }
            Ok(())
        }
        fn remove(&self) -> Result<bool> {
            self.step("remove ours")?;
            assert_ne!(self.ours.get(), Our::Running, "removed while running");
            Ok(self.ours.replace(Our::Missing) != Our::Missing)
        }
    }

    fn at(steps: &[&str], name: &str) -> usize {
        steps.iter().position(|s| *s == name).unwrap()
    }

    #[test]
    fn install_swaps_and_undo_swaps_back() {
        let folder = Folder::new("install");
        let (pc, journal) = (Pretend::new(), Journal::new(&folder.0));
        install(&pc, &journal, CLOCK, &pc).unwrap();
        assert_eq!(pc.now(), (OFF, Our::Running));
        assert!(undo(&pc, &journal, CLOCK, &pc).unwrap());
        assert_eq!(pc.now(), (BEFORE, Our::Missing));
        assert!(!undo(&pc, &journal, CLOCK, &pc).unwrap());
    }

    /// Two services correcting the same clock would work against each other.
    #[test]
    fn the_two_never_run_at_the_same_time() {
        let folder = Folder::new("install-order");
        let (pc, journal) = (Pretend::new(), Journal::new(&folder.0));
        install(&pc, &journal, CLOCK, &pc).unwrap();
        let steps = pc.steps.borrow().clone();
        assert!(at(&steps, "stop Windows'") < at(&steps, "start ours"));
        pc.then(None);
        undo(&pc, &journal, CLOCK, &pc).unwrap();
        let steps = pc.steps.borrow().clone();
        assert!(at(&steps, "stop ours") < at(&steps, "start Windows'"));
        assert!(at(&steps, "start Windows'") < at(&steps, "remove ours"));
    }

    #[test]
    fn installing_again_still_remembers_the_first_settings() {
        let folder = Folder::new("install-again");
        let (pc, journal) = (Pretend::new(), Journal::new(&folder.0));
        install(&pc, &journal, CLOCK, &pc).unwrap();
        install(&pc, &journal, CLOCK, &pc).unwrap();
        assert_eq!(pc.now(), (OFF, Our::Running));
        undo(&pc, &journal, CLOCK, &pc).unwrap();
        assert_eq!(pc.now(), (BEFORE, Our::Missing));
    }

    #[test]
    fn an_install_that_fails_anywhere_puts_everything_back() {
        for number in 0.. {
            let folder = Folder::new("install-fails");
            let (pc, journal) = (Pretend::new(), Journal::new(&folder.0));
            pc.then(Some(Trouble::Error(number)));
            if install(&pc, &journal, CLOCK, &pc).is_ok() {
                assert!(number > 6, "only {number} steps were tried");
                break;
            }
            assert_eq!(pc.now(), (BEFORE, Our::Missing), "step {number}");
            assert_eq!(journal.read("time").unwrap(), None);
        }
    }

    /// The power goes out at every step of installing, then at every step of undoing.
    #[test]
    fn undo_works_after_a_power_cut_at_any_step() {
        let cut = |work: &dyn Fn()| match catch_unwind(AssertUnwindSafe(work)) {
            Ok(()) => false,
            Err(e) if e.downcast_ref() == Some(&"cut") => true,
            Err(bug) => resume_unwind(bug),
        };
        let mut tried = 0;
        for first in 0.. {
            let mut first_cut = true;
            for second in 0.. {
                let folder = Folder::new("install-cut");
                let (pc, journal) = (Pretend::new(), Journal::new(&folder.0));
                pc.then(Some(Trouble::PowerCut(first)));
                first_cut = cut(&|| install(&pc, &journal, CLOCK, &pc).unwrap());
                pc.then(Some(Trouble::PowerCut(second)));
                let second_cut = cut(&|| assert!(undo(&pc, &journal, CLOCK, &pc).is_ok()));
                pc.then(None);
                undo(&pc, &journal, CLOCK, &pc).unwrap();
                assert_eq!(pc.now(), (BEFORE, Our::Missing), "{first}, {second}");
                tried += 1;
                if !second_cut {
                    break;
                }
            }
            if !first_cut {
                break;
            }
        }
        assert!(tried > 30, "only {tried} were tried");
    }

    #[test]
    fn windows_own_comes_back_even_if_ours_will_not_go() {
        for bad in ["stop ours", "remove ours"] {
            let folder = Folder::new("install-stuck");
            let (pc, journal) = (Pretend::new(), Journal::new(&folder.0));
            install(&pc, &journal, CLOCK, &pc).unwrap();
            pc.then(Some(Trouble::Always(bad)));
            assert!(undo(&pc, &journal, CLOCK, &pc).is_err());
            assert_eq!(pc.windows.get(), BEFORE);
            // Once the trouble is over, another undo finishes the job.
            pc.then(None);
            assert!(undo(&pc, &journal, CLOCK, &pc).unwrap());
            assert_eq!(pc.now(), (BEFORE, Our::Missing));
        }
    }

    #[test]
    fn beside_leaves_windows_own_alone() {
        let folder = Folder::new("beside");
        let (pc, journal) = (Pretend::new(), Journal::new(&folder.0));
        for _ in 0..2 {
            beside(&pc, &journal, CLOCK, &pc).unwrap();
            assert_eq!(pc.now(), (BEFORE, Our::Running));
        }
        let steps = pc.steps.borrow().clone();
        assert!(!steps.contains(&"set Windows'") && !steps.contains(&"stop Windows'"));
        assert!(undo(&pc, &journal, CLOCK, &pc).unwrap());
        assert_eq!(pc.now(), (BEFORE, Our::Missing));
    }

    #[test]
    fn beside_and_in_its_place_follow_each_other() {
        let folder = Folder::new("beside-then");
        let (pc, journal) = (Pretend::new(), Journal::new(&folder.0));
        beside(&pc, &journal, CLOCK, &pc).unwrap();
        install(&pc, &journal, CLOCK, &pc).unwrap();
        assert_eq!(pc.now(), (OFF, Our::Running));
        beside(&pc, &journal, CLOCK, &pc).unwrap();
        assert_eq!(pc.now(), (BEFORE, Our::Running));
        assert_eq!(journal.read("time").unwrap(), None);
    }

    #[test]
    fn beside_that_fails_anywhere_leaves_nothing_of_ours() {
        for replaced in [false, true] {
            for number in 0.. {
                let folder = Folder::new("beside-fails");
                let (pc, journal) = (Pretend::new(), Journal::new(&folder.0));
                if replaced {
                    install(&pc, &journal, CLOCK, &pc).unwrap();
                }
                pc.then(Some(Trouble::Error(number)));
                if beside(&pc, &journal, CLOCK, &pc).is_ok() {
                    assert!(number > 3, "only {number} steps were tried");
                    break;
                }
                assert!(number < 100, "it never works");
                assert_eq!(pc.now(), (BEFORE, Our::Missing), "step {number}");
                assert_eq!(journal.read("time").unwrap(), None);
            }
        }
    }

    const BACK_ON: Settings = Settings {
        start: Start::AutomaticDelayed,
        running: true,
    };
    const SOON: Duration = Duration::from_millis(400);

    fn installed(name: &str) -> (Folder, Pretend, Journal) {
        let folder = Folder::new(name);
        let (pc, journal) = (Pretend::new(), Journal::new(&folder.0));
        install(&pc, &journal, CLOCK, &pc).unwrap();
        (folder, pc, journal)
    }

    #[test]
    fn windows_own_goes_off_again_while_ours_keeps_running() {
        let (_folder, pc, journal) = installed("check-back-on");
        pc.windows.set(BACK_ON);
        let found = check(&pc, &journal, CLOCK, &pc, SOON).unwrap();
        assert_eq!((found.back_on, found.failed), (true, false));
        assert_eq!(pc.now(), (OFF, Our::Running));
        let found = check(&pc, &journal, CLOCK, &pc, SOON).unwrap();
        assert_eq!((found.back_on, found.failed), (false, false));
    }

    /// Then Windows' own is needed, so it isn't switched off first. And there is nothing to wait for.
    #[test]
    fn ours_that_crashed_for_good_is_reported_at_once() {
        for ours in [Our::Crashed, Our::Missing] {
            let (_folder, pc, journal) = installed("check-crashed");
            pc.windows.set(BACK_ON);
            pc.ours.set(ours);
            let start = Instant::now();
            let found = check(&pc, &journal, CLOCK, &pc, Duration::from_secs(9)).unwrap();
            assert_eq!((found.back_on, found.failed), (false, true));
            assert!(start.elapsed() < Duration::from_secs(1));
            assert_eq!(pc.windows.get(), BACK_ON);
        }
    }

    /// An undo or a shutdown is under way.
    #[test]
    fn ours_that_was_stopped_is_left_alone() {
        let (_folder, pc, journal) = installed("check-stopped");
        pc.windows.set(BACK_ON);
        pc.ours.set(Our::Stopped);
        let found = check(&pc, &journal, CLOCK, &pc, SOON).unwrap();
        assert_eq!((found.back_on, found.failed), (false, false));
        assert_eq!(pc.windows.get(), BACK_ON);
    }

    /// Windows can't ask for help while we are already busy, so nobody else would notice.
    #[test]
    fn a_crash_during_the_check_is_noticed() {
        let (_folder, pc, journal) = installed("check-crash");
        pc.windows.set(BACK_ON);
        pc.crash.set(Some(1000));
        let found = check(&pc, &journal, CLOCK, &pc, SOON).unwrap();
        assert_eq!((found.back_on, found.failed), (true, true));
    }

    #[test]
    fn a_crash_that_windows_deals_with_itself_is_left_to_windows() {
        let (_folder, pc, journal) = installed("check-restart");
        pc.windows.set(BACK_ON);
        pc.crash.set(Some(3));
        let found = check(&pc, &journal, CLOCK, &pc, Duration::from_secs(9)).unwrap();
        assert_eq!((found.back_on, found.failed), (true, false));
        assert_eq!(pc.ours.get(), Our::Running);
    }
}
