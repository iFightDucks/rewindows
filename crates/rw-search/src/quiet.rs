//! Gives memory back to Windows while nobody searches.

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};

use crate::pipe::check;

/// Whether anybody searched lately. Every copy is about the same searches.
#[derive(Clone, Default)]
pub struct Quiet {
    asked: Arc<AtomicBool>,
}

impl Quiet {
    pub fn somebody_asked(&self) {
        self.asked.store(true, Ordering::Relaxed);
    }

    /// To be called every few minutes. Returns true at the first call after which nobody asked
    /// anything, and not again until somebody has.
    pub fn just_began(&self, was_quiet: &mut bool) -> bool {
        let quiet = !self.asked.swap(false, Ordering::Relaxed);
        let before = std::mem::replace(was_quiet, quiet);
        quiet && !before
    }
}

/// Windows keeps the index compressed or on the disk from now on, and fetches the parts it needs.
pub fn give_back() -> io::Result<()> {
    // SAFETY: this program, and "as little as possible" in Windows' own notation.
    check(unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };

    fn used() -> usize {
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        let size = size_of_val(&counters) as u32;
        // SAFETY: the size is that of the counters in bytes.
        check(unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) }).unwrap();
        counters.WorkingSetSize
    }

    #[test]
    fn memory_is_given_back_and_still_there() {
        let index = vec![7u8; 200 << 20];
        let before = used();
        assert!(before > 200 << 20);
        give_back().unwrap();
        // Not all of it, because the other tests go on.
        assert!(used() < before - (150 << 20), "{} MB", used() >> 20);
        assert!(index.iter().step_by(4096).all(|b| *b == 7));
    }

    #[test]
    fn quiet_begins_once_after_the_last_question() {
        let quiet = Quiet::default();
        let mut was_quiet = false;
        let mut look = || quiet.just_began(&mut was_quiet);
        assert!(look());
        assert!(!look());
        quiet.clone().somebody_asked();
        assert!(!look());
        assert!(look());
        assert!(!look());
    }
}
