//! Switches a Windows service off and puts it back exactly as it was.

use std::fmt;

pub mod install;
pub mod journal;
pub mod log;
pub mod swap;
pub mod windows;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// When Windows starts a service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Automatic,
    AutomaticDelayed,
    Manual,
    Disabled,
}

/// The settings of a service that we change, and so have to put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub start: Start,
    pub running: bool,
}

impl fmt::Display for Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let start = match self.start {
            Start::Automatic => "automatic start",
            Start::AutomaticDelayed => "automatic start (delayed)",
            Start::Manual => "manual start",
            Start::Disabled => "disabled",
        };
        let running = if self.running {
            "running"
        } else {
            "not running"
        };
        write!(f, "{start}, {running}")
    }
}

#[cfg(test)]
mod testing {
    use std::{fs, path::PathBuf};

    /// A folder of its own for one test, removed afterwards.
    pub struct Folder(pub PathBuf);

    impl Folder {
        pub fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("rw-core-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
