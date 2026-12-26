//! The settings saved before a change, one small text file for each piece.

use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};

use crate::{Result, Settings, Start};

/// How each start mode is written in the file.
const STARTS: [(&str, Start); 4] = [
    ("automatic", Start::Automatic),
    ("automatic-delayed", Start::AutomaticDelayed),
    ("manual", Start::Manual),
    ("disabled", Start::Disabled),
];

/// What a service looked like before we changed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub service: String,
    pub settings: Settings,
}

pub struct Journal {
    folder: PathBuf,
}

impl Journal {
    pub fn new(folder: &Path) -> Self {
        Self {
            folder: folder.to_path_buf(),
        }
    }

    pub fn file(&self, piece: &str) -> PathBuf {
        self.folder.join(format!("{piece}.txt"))
    }

    /// The saved settings, or `None` if nothing was saved. A file that can't be understood is an error.
    pub fn read(&self, piece: &str) -> Result<Option<Saved>> {
        let file = self.file(piece);
        match fs::read_to_string(&file) {
            Ok(text) => match parse(&text) {
                Some(saved) => Ok(Some(saved)),
                None => Err(format!("the saved settings in {} are damaged", file.display()).into()),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("can't read {}: {e}", file.display()).into()),
        }
    }

    /// Saves the settings so that even a power cut leaves either the whole file or none.
    pub fn save(&self, piece: &str, saved: &Saved) -> Result<()> {
        fs::create_dir_all(&self.folder)?;
        let unfinished = self.folder.join(format!("{piece}.new"));
        let mut file = fs::File::create(&unfinished)?;
        file.write_all(text(saved).as_bytes())?;
        file.sync_all()?;
        fs::rename(&unfinished, self.file(piece))?;
        // Again, so the new name is on the disk too before anything else changes.
        file.sync_all()?;
        Ok(())
    }

    pub fn remove(&self, piece: &str) -> Result<()> {
        fs::remove_file(self.file(piece))?;
        Ok(())
    }
}

fn text(saved: &Saved) -> String {
    let (start, _) = STARTS
        .iter()
        .find(|(_, start)| *start == saved.settings.start)
        .expect("every start mode has a name");
    let running = if saved.settings.running { "yes" } else { "no" };
    format!(
        "service={}\nstart={start}\nrunning={running}\n",
        saved.service
    )
}

/// Every line must be there, in order and complete.
fn parse(text: &str) -> Option<Saved> {
    let mut lines = text.lines();
    let mut value = |name: &str| lines.next()?.strip_prefix(name)?.strip_prefix('=');
    let service = value("service")?.to_string();
    let start = value("start")?;
    let (_, start) = STARTS.iter().find(|(name, _)| *name == start)?;
    let running = match value("running")? {
        "yes" => true,
        "no" => false,
        _ => return None,
    };
    Some(Saved {
        service,
        settings: Settings {
            start: *start,
            running,
        },
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::{Start, testing::Folder};

    fn clock(start: Start, running: bool) -> Saved {
        Saved {
            service: "W32Time".into(),
            settings: Settings { start, running },
        }
    }

    #[test]
    fn nothing_saved_is_not_an_error() {
        let folder = Folder::new("journal-empty");
        assert_eq!(Journal::new(&folder.0).read("time").unwrap(), None);
    }

    #[test]
    fn every_setting_reads_back_the_same() {
        let folder = Folder::new("journal-same");
        let journal = Journal::new(&folder.0);
        for start in [
            Start::Automatic,
            Start::AutomaticDelayed,
            Start::Manual,
            Start::Disabled,
        ] {
            for running in [true, false] {
                let saved = clock(start, running);
                journal.save("time", &saved).unwrap();
                assert_eq!(journal.read("time").unwrap(), Some(saved));
            }
        }
    }

    /// Files written by this version must stay readable, so the text itself is part of the promise.
    #[test]
    fn reads_the_published_format() {
        let folder = Folder::new("journal-format");
        let journal = Journal::new(&folder.0);
        fs::write(
            journal.file("time"),
            "service=W32Time\nstart=automatic-delayed\nrunning=yes\n",
        )
        .unwrap();
        assert_eq!(
            journal.read("time").unwrap(),
            Some(clock(Start::AutomaticDelayed, true))
        );
    }

    #[test]
    fn a_cut_off_file_is_refused_not_guessed() {
        let folder = Folder::new("journal-cut");
        let journal = Journal::new(&folder.0);
        let whole = "service=W32Time\nstart=automatic-delayed\nrunning=yes";
        for length in 0..whole.len() {
            fs::write(journal.file("time"), &whole[..length]).unwrap();
            assert!(
                journal.read("time").is_err(),
                "accepted {:?}",
                &whole[..length]
            );
        }
    }

    #[test]
    fn a_save_that_was_cut_off_does_not_count_or_get_in_the_way() {
        let folder = Folder::new("journal-half");
        let journal = Journal::new(&folder.0);
        let saved = clock(Start::Manual, true);
        journal.save("time", &saved).unwrap();
        // The state after a power cut: only the unfinished file exists.
        fs::rename(journal.file("time"), folder.0.join("time.new")).unwrap();
        assert_eq!(journal.read("time").unwrap(), None);
        journal.save("time", &saved).unwrap();
        assert_eq!(journal.read("time").unwrap(), Some(saved));
        assert!(!folder.0.join("time.new").exists());
    }

    #[test]
    fn remove_forgets_one_piece_only() {
        let folder = Folder::new("journal-remove");
        let journal = Journal::new(&folder.0);
        journal.save("time", &clock(Start::Manual, true)).unwrap();
        journal
            .save("search", &clock(Start::Automatic, true))
            .unwrap();
        journal.remove("time").unwrap();
        assert_eq!(journal.read("time").unwrap(), None);
        assert!(journal.read("search").unwrap().is_some());
    }
}
