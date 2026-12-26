//! The two folders the service uses, and its log.

use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Where the program and its log live. The bases are passed in so tests can use a temporary folder.
pub struct Places {
    program_base: PathBuf,
    data_base: PathBuf,
}

impl Places {
    pub fn new(program_files: &Path, program_data: &Path) -> Self {
        Self {
            program_base: program_files.join("rewindows"),
            data_base: program_data.join("rewindows"),
        }
    }

    pub fn exe(&self) -> PathBuf {
        self.program_base.join("hello").join("rw-hello.exe")
    }

    pub fn log(&self) -> PathBuf {
        self.data_base.join("hello").join("log.txt")
    }

    pub fn copy_program(&self, from: &Path) -> io::Result<()> {
        fs::create_dir_all(self.program_base.join("hello"))?;
        fs::copy(from, self.exe()).map(drop)
    }

    /// Adds one line to the log: seconds since 1970, then the text.
    pub fn note(&self, text: &str) -> io::Result<()> {
        fs::create_dir_all(self.data_base.join("hello"))?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.log())?;
        writeln!(log, "{now} {text}")
    }

    /// Removes everything the service put on disk, and nothing that belongs to other pieces.
    pub fn remove(&self) -> io::Result<()> {
        for base in [&self.program_base, &self.data_base] {
            remove_folder(&base.join("hello"))?;
            // Only succeeds when empty, so other pieces keep their files.
            let _ = fs::remove_dir(base);
        }
        Ok(())
    }
}

/// A program that has just stopped can stay locked for a moment, so try for five seconds.
fn remove_folder(folder: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::remove_dir_all(folder) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(_) if tries < 20 => tries += 1,
            result => return result,
        }
        thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(name: &str) -> (PathBuf, Places) {
        let root = std::env::temp_dir().join(format!("rw-hello-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let places = Places::new(&root.join("Program Files"), &root.join("ProgramData"));
        (root, places)
    }

    #[test]
    fn log_keeps_earlier_lines() {
        let (root, places) = places("log");
        places.note("started").unwrap();
        places.note("stopped").unwrap();
        let log = fs::read_to_string(places.log()).unwrap();
        let words: Vec<_> = log.lines().map(|l| l.split_once(' ').unwrap().1).collect();
        assert_eq!(words, ["started", "stopped"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remove_leaves_nothing_behind() {
        let (root, places) = places("remove");
        places
            .copy_program(&std::env::current_exe().unwrap())
            .unwrap();
        places.note("started").unwrap();
        assert!(places.exe().exists());
        places.remove().unwrap();
        assert!(!root.join("Program Files/rewindows").exists());
        assert!(!root.join("ProgramData/rewindows").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remove_keeps_other_pieces() {
        let (root, places) = places("others");
        let other = root.join("ProgramData/rewindows/journal");
        fs::create_dir_all(&other).unwrap();
        places.note("started").unwrap();
        places.remove().unwrap();
        assert!(other.exists());
        assert!(!places.log().exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remove_twice_is_fine() {
        let (_, places) = places("twice");
        places.remove().unwrap();
        places.remove().unwrap();
    }
}
