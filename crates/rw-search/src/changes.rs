//! Keeps the index up to date with the drive's change log (`USN_RECORD_V2`).
//!
//! The log only says which files something happened to. What they are called now comes from their own
//! records, because a file can have changed again since, and can have several names.

use std::{
    collections::BTreeSet,
    io, mem,
    sync::{PoisonError, RwLock},
};

use crate::{
    index::Index,
    ntfs::{self, Record},
};

/// Where the current state of a file comes from.
pub trait Records {
    /// Returns nothing if there is no such file anymore.
    fn record(&self, number: u32) -> io::Result<Option<Record>>;
    /// The numbers of everything that is directly in a folder. Nothing if it can't be opened.
    fn inside(&self, folder: u32) -> io::Result<Vec<u32>>;
}

/// Created, deleted, renamed (one entry for the old name and one for the new), or its hard links.
const MOVED: u32 = 0x100 | 0x200 | 0x1000 | 0x2000 | 0x1_0000;

/// The files that something happened to, from a piece of the log. The folder of a file counts too if
/// the file is new in it or gone, because that changes the folder's date.
pub fn changed(mut log: &[u8]) -> BTreeSet<u32> {
    let mut numbers = BTreeSet::new();
    while let Some(length) = read_entry(log, &mut numbers) {
        log = &log[length..];
    }
    numbers
}

/// Returns the length of the entry, or nothing at the end of the log.
fn read_entry(log: &[u8], numbers: &mut BTreeSet<u32>) -> Option<usize> {
    let length = ntfs::u32_at(log, 0)? as usize;
    let entry = log.get(..length).filter(|e| e.len() >= 0x3c)?;
    numbers.insert(ntfs::number(entry, 8)?);
    if ntfs::u32_at(entry, 0x28)? & MOVED != 0 {
        numbers.insert(ntfs::number(entry, 16)?);
    }
    Some(length)
}

/// Looks up what became of these files.
pub fn apply(
    index: &RwLock<Index>,
    drive: &impl Records,
    numbers: &BTreeSet<u32>,
) -> io::Result<()> {
    let mut opened = apply_once(index, drive, numbers)?;
    // What was in a folder that was left out isn't known yet, and there can be more folders in it.
    while !opened.is_empty() {
        let mut numbers = BTreeSet::new();
        for folder in opened {
            numbers.extend(drive.inside(folder)?);
        }
        opened = apply_once(index, drive, &numbers)?;
    }
    Ok(())
}

/// Returns the folders that aren't left out anymore.
fn apply_once(
    index: &RwLock<Index>,
    drive: &impl Records,
    numbers: &BTreeSet<u32>,
) -> io::Result<Vec<u32>> {
    let mut news = vec![];
    for &number in numbers {
        let mut found = (number, drive.record(number)?);
        if let Some(main) = found.1.as_ref().and_then(|r| r.belongs_to) {
            news.push((number, None));
            let record = drive.record(main)?.filter(|r| r.belongs_to.is_none());
            found = (main, record);
        }
        if let (number, Some(record)) = &mut found {
            for other in mem::take(&mut record.names_in) {
                let more = drive.record(other)?;
                let more = more.filter(|r| r.belongs_to == Some(*number));
                record.names.extend(more.into_iter().flat_map(|r| r.names));
            }
        }
        news.push(found);
    }
    // Searches wait from here on, so everything slow is done by now.
    let mut index = index.write().unwrap_or_else(PoisonError::into_inner);
    let mut opened = vec![];
    for (number, record) in &news {
        match record {
            None => index.remove(*number),
            Some(r) if r.names_unknown && index.knows(*number) => index.refresh(*number, r),
            Some(r) => {
                if index.put(*number, r) {
                    opened.push(*number);
                }
            }
        }
    }
    index.settle(news.iter().map(|(number, _)| *number));
    Ok(opened)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::{disk::change, index::Order, messages::tests::index, ntfs::Name, query::parse};

    const CREATED: u32 = 0x100;
    const DELETED: u32 = 0x200;
    const RENAMED: u32 = 0x2000;
    const LINKED: u32 = 0x1_0000;
    const WRITTEN: u32 = 1;

    impl Records for HashMap<u32, Record> {
        fn record(&self, number: u32) -> io::Result<Option<Record>> {
            let copy = |r: &Record| Record {
                belongs_to: r.belongs_to,
                is_folder: r.is_folder,
                modified: r.modified,
                names: r.names.clone(),
                names_in: r.names_in.clone(),
                names_unknown: r.names_unknown,
                ..Record::default()
            };
            Ok(self.get(&number).map(copy))
        }

        fn inside(&self, folder: u32) -> io::Result<Vec<u32>> {
            let is_inside = |r: &Record| r.names.iter().any(|n| n.folder == folder);
            let all = self.iter().filter(|(_, r)| is_inside(r));
            Ok(all.map(|(number, _)| *number).collect())
        }
    }

    fn record(folder: u32, text: &str) -> Record {
        let names = vec![Name {
            folder,
            text: text.into(),
        }];
        Record {
            modified: Some(99),
            names,
            ..Record::default()
        }
    }

    fn paths(index: &RwLock<Index>, text: &str) -> Vec<String> {
        let index = index.read().unwrap();
        let found = index.search(&parse(text).unwrap(), Order::Name, 0, 100);
        let path = |f: &crate::index::File| format!(r"{}\{}", f.folder, f.name);
        found.files.iter().map(path).collect()
    }

    #[test]
    fn reads_the_log() {
        let log = [
            change(40, 20, WRITTEN, "a"),
            change(41, 21, CREATED, "longer name.txt"),
            change(42, 22, DELETED, "b"),
            change(43, 23, RENAMED, "c"),
            change(44, 24, LINKED, "d"),
            change(40, 20, WRITTEN, "a"),
        ]
        .concat();
        let expected = [21, 22, 23, 24, 40, 41, 42, 43, 44];
        assert!(changed(&log).into_iter().eq(expected));
        assert!(changed(&[]).is_empty());
    }

    #[test]
    fn a_broken_log_never_causes_a_crash() {
        let log = [change(40, 20, CREATED, "a"), change(41, 20, CREATED, "b")].concat();
        for length in 0..log.len() {
            changed(&log[..length]);
        }
        for place in 0..log.len() {
            for value in [0, 1, 0x7f, 0xff] {
                let mut log = log.clone();
                log[place] = value;
                changed(&log);
            }
        }
    }

    #[test]
    fn new_renamed_and_deleted_files() {
        let index = RwLock::new(index());
        let mut drive =
            HashMap::from([(40, record(20, "new.txt")), (31, record(5, "renamed.txt"))]);
        apply(&index, &drive, &BTreeSet::from([30, 31, 40])).unwrap();
        assert_eq!(
            paths(&index, "txt"),
            [r"C:\Docs\new.txt", r"C:\renamed.txt"]
        );
        drive.clear();
        apply(&index, &drive, &BTreeSet::from([40])).unwrap();
        assert_eq!(paths(&index, "txt"), [r"C:\renamed.txt"]);
    }

    #[test]
    fn names_in_other_records_count() {
        let index = RwLock::new(index());
        let mut main = record(20, "one.txt");
        main.names_in = vec![70, 71, 72, 73];
        let mut more = record(5, "two.txt");
        more.belongs_to = Some(40);
        // This one was given to another file in the meantime.
        let mut other = record(5, "other.txt");
        other.belongs_to = Some(41);
        let drive = HashMap::from([
            (40, main),
            (70, more),
            (71, other),
            (72, record(5, "x.txt")),
        ]);
        apply(&index, &drive, &BTreeSet::from([40])).unwrap();
        assert_eq!(
            paths(&index, "one|two|other|x.txt"),
            [r"C:\Docs\one.txt", r"C:\two.txt"]
        );
    }

    /// A change in such a record is a change of the file it belongs to.
    #[test]
    fn a_record_of_another_file_leads_to_that_file() {
        let index = RwLock::new(index());
        let mut more = record(5, "far.txt");
        more.belongs_to = Some(31);
        let mut main = record(20, "near.txt");
        main.names_in = vec![70];
        let drive = HashMap::from([(31, main), (70, more)]);
        apply(&index, &drive, &BTreeSet::from([70])).unwrap();
        assert_eq!(
            paths(&index, "far|near"),
            [r"C:\far.txt", r"C:\Docs\near.txt"]
        );
    }

    fn folder(inside: u32, text: &str) -> Record {
        Record {
            is_folder: true,
            ..record(inside, text)
        }
    }

    #[test]
    fn what_comes_out_of_a_left_out_folder_is_looked_up() {
        let index = RwLock::new(index());
        let mut drive = HashMap::from([
            (40, folder(5, "node_modules")),
            (41, folder(40, "package")),
            (42, folder(41, "lib")),
            (43, record(42, "deep.js")),
            (44, folder(41, ".git")),
            (45, record(44, "config.js")),
        ]);
        apply(&index, &drive, &BTreeSet::from([40, 41, 42, 43, 44, 45])).unwrap();
        assert_eq!(paths(&index, "js"), [""; 0]);
        drive.insert(41, folder(20, "mine"));
        apply(&index, &drive, &BTreeSet::from([41])).unwrap();
        assert_eq!(paths(&index, "js"), [r"C:\Docs\mine\lib\deep.js"]);
        drive.insert(41, folder(40, "package"));
        apply(&index, &drive, &BTreeSet::from([41])).unwrap();
        assert_eq!(paths(&index, "js|mine|lib"), [""; 0]);
    }

    /// Whatever the order of their numbers is.
    #[test]
    fn new_folders_are_left_out_together_with_their_files() {
        let index = RwLock::new(index());
        let drive = HashMap::from([
            (43, folder(5, "node_modules")),
            (42, folder(43, "package")),
            (41, folder(42, "lib")),
            (40, record(41, "deep.js")),
        ]);
        apply(&index, &drive, &BTreeSet::from([40, 41, 42, 43])).unwrap();
        assert_eq!(paths(&index, "js|lib|package"), [""; 0]);
        assert_eq!(paths(&index, "node_modules"), [r"C:\node_modules"]);
    }

    /// Better old names than none.
    #[test]
    fn unknown_names_stay_as_they_were() {
        let index = RwLock::new(index());
        let mut unknown = record(20, "one of many.txt");
        unknown.names_unknown = true;
        let drive = HashMap::from([(31, unknown)]);
        apply(&index, &drive, &BTreeSet::from([31])).unwrap();
        assert_eq!(paths(&index, "übung 2"), [r"C:\Docs\übung 2.txt"]);
        let index = index.read().unwrap();
        let found = index.search(&parse("übung 2").unwrap(), Order::Name, 0, 1);
        assert_eq!(found.files[0].modified, 99);
    }
}
