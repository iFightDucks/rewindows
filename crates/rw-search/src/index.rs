//! Every name on the drive, ready to be searched.

use std::{
    cmp::Ordering,
    collections::HashMap,
    io::{self, Read, Seek},
    mem, thread,
};

use crate::{
    ntfs::{Name, Record},
    query::{self, Query, Test},
    sparse::{Bits, NONE, Numbers, step},
    table,
};

/// What is in folders with these names is left out. Developer tools, browsers and Windows itself fill them
/// with so many files that nobody could find their own between them. The folders themselves are kept.
pub const LEFT_OUT: [&str; 16] = [
    "$recycle.bin",
    ".cache",
    ".git",
    ".gradle",
    ".next",
    ".rustup",
    ".venv",
    "__pycache__",
    // Where the Python tool uv keeps every package it ever unpacked
    "archive-v0",
    // Where browsers keep parts of pages
    "cache_data",
    "cachestorage",
    "code cache",
    "node_modules",
    "site-packages",
    "venv",
    "winsxs",
];

/// The folder that everything else is in always has this number.
const ROOT: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Name,
    NameBackwards,
    OldestFirst,
    NewestFirst,
}

#[derive(Debug, PartialEq, Eq)]
pub struct File<'a> {
    pub name: &'a str,
    /// Without a backslash at the end.
    pub folder: String,
    pub is_folder: bool,
    /// In seconds since 1970.
    pub modified: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Found<'a> {
    /// How many there are, also if fewer were asked for.
    pub total: usize,
    pub files: Vec<File<'a>>,
}

/// The numbers below this are Windows' own hidden files, such as the file table itself.
const FIRST_NORMAL: u32 = 16;
/// The longest path Windows allows has fewer folders than this.
const DEEPEST: usize = 16_384;
/// Below this many names, starting threads takes longer than searching.
const WORTH_A_THREAD: usize = 20_000;
/// Old names are left lying around until there are this many bytes, and they are more than a quarter.
const WORTH_CLEANING: usize = 1 << 16;

pub struct Index {
    drive: String,
    /// All names behind each other. The few whose small letters Windows' oldest alphabet doesn't have
    /// are followed by a copy in small letters.
    text: String,
    /// How much of the text belongs to names that are gone, at most. Files can share a name.
    garbage: usize,
    entries: Vec<Entry>,
    /// Entries that can be used again.
    free: Vec<u32>,
    /// The first name of every file.
    first: Numbers,
    /// The folders whose contents are left out, also those that are left out themselves.
    left_out: Bits,
    /// Whether a folder was left out whose contents may still be here.
    unsettled: bool,
}

/// One name of one file.
#[derive(Clone, Copy)]
struct Entry {
    /// `NONE` if this entry is free.
    number: u32,
    folder: u32,
    /// The next name of the same file.
    next: u32,
    start: u32,
    /// In seconds since 1970.
    modified: u32,
    length: u16,
    /// The length of the copy in small letters, or 0 if there is none. The highest bit says whether
    /// this is a folder.
    small: u16,
}

const IS_FOLDER: u16 = 1 << 15;

impl Entry {
    fn is_folder(&self) -> bool {
        self.small & IS_FOLDER != 0
    }

    fn small(&self) -> usize {
        usize::from(self.small & !IS_FOLDER)
    }

    fn size(&self) -> usize {
        usize::from(self.length) + self.small()
    }
}

impl Index {
    /// An empty one, for a drive such as `C:`.
    pub fn new(drive: &str) -> Self {
        Self {
            drive: drive.into(),
            text: String::new(),
            garbage: 0,
            entries: vec![],
            free: vec![],
            first: Numbers::default(),
            left_out: Bits::default(),
            unsettled: false,
        }
    }

    /// Reads the whole drive.
    pub fn read(name: &str, drive: &mut (impl Read + Seek)) -> io::Result<Self> {
        let mut index = Self::new(name);
        let mut elsewhere = vec![];
        // The dates of files that are only known by names that are elsewhere.
        let mut dates = HashMap::new();
        table::read(drive, |number, record| match record.belongs_to {
            None => {
                index.put(number, &record);
                let more =
                    record.names.is_empty() || !record.names_in.is_empty() || record.names_unknown;
                // The names in this record can all be in folders that are left out.
                if more && !index.knows(number) {
                    dates.insert(number, (record.modified.unwrap_or(0), record.is_folder));
                }
            }
            Some(other) => {
                let names = record.names.into_iter();
                let kept = names.filter(|n| !index.left_out.has(n.folder));
                elsewhere.extend(kept.map(|n| (other, n)));
            }
        })?;
        for (number, name) in elsewhere {
            let known = index.first.get(number);
            let known = (known != NONE).then(|| &index.entries[known as usize]);
            let known = known.map(|e| (e.modified, e.is_folder()));
            // A damaged record can claim to belong to one that doesn't exist.
            if let Some((modified, is_folder)) = known.or(dates.get(&number).copied()) {
                index.add(number, &name, modified, is_folder);
            }
        }
        // Many folders came later in the table than what is in them.
        index.unsettled = true;
        index.settle([]);
        index.close_gaps();
        Ok(index)
    }

    /// Adds a file or folder, or replaces what was known about it. Returns true for a folder that was
    /// left out until now and isn't anymore, because then nobody knows yet what is in it. Once all news
    /// that belong together are in, `settle` has to be called.
    pub fn put(&mut self, number: u32, record: &Record) -> bool {
        if self.is_same(number, record) {
            self.refresh(number, record);
            return false;
        }
        let was_known = self.knows(number);
        let was_left_out = self.left_out.has(number);
        self.remove(number);
        for name in &record.names {
            self.add(number, name, record.modified.unwrap_or(0), record.is_folder);
        }
        let is_left_out = self.left_out.has(number);
        self.unsettled |= is_left_out && was_known && !was_left_out;
        record.is_folder && was_left_out && !is_left_out
    }

    /// Whether this only has another date than what is known. Files with several names never count,
    /// because they are rare.
    fn is_same(&self, number: u32, record: &Record) -> bool {
        let at = self.first.get(number);
        let ([name], true) = (&record.names[..], at != NONE) else {
            return false;
        };
        let entry = &self.entries[at as usize];
        entry.next == NONE
            && entry.is_folder() == record.is_folder
            && entry.folder == name.folder
            && self.name(entry) == name.text
    }

    /// Lets go of everything that turns out to be in a folder that is left out. `numbers` are those of
    /// everything that is new, because its folder can have come later.
    pub fn settle(&mut self, numbers: impl IntoIterator<Item = u32>) {
        for number in numbers {
            let mut at = self.first.get(number);
            while at != NONE {
                let next = self.entries[at as usize].next;
                self.settle_one(at);
                at = next;
            }
        }
        if mem::take(&mut self.unsettled) {
            for at in 0..self.entries.len() as u32 {
                self.settle_one(at);
            }
            self.unsettled = false;
        }
        self.clean_if_worth_it();
    }

    fn settle_one(&mut self, at: u32) {
        let entry = self.entries[at as usize];
        if entry.number == NONE || !self.is_in_left_out(&entry) {
            return;
        }
        if entry.is_folder() {
            // Something could be in it.
            self.left_out.set(entry.number, true);
            self.unsettled = true;
        }
        // Takes this name out of the row of names of its file.
        let first = self.first.get(entry.number);
        if first == at {
            self.first.set(entry.number, entry.next);
        } else {
            let mut before = first;
            while self.entries[before as usize].next != at {
                before = self.entries[before as usize].next;
            }
            self.entries[before as usize].next = entry.next;
        }
        self.release(at);
    }

    fn is_in_left_out(&self, entry: &Entry) -> bool {
        let mut folder = entry.folder;
        for _ in 0..DEEPEST {
            if self.left_out.has(folder) {
                return true;
            }
            match self.first.get(folder) {
                at if at != NONE && folder != ROOT => folder = self.entries[at as usize].folder,
                _ => return false,
            }
        }
        false
    }

    /// Takes over everything but the names.
    pub fn refresh(&mut self, number: u32, record: &Record) {
        let mut at = self.first.get(number);
        while at != NONE {
            let entry = &mut self.entries[at as usize];
            entry.modified = record.modified.unwrap_or(0);
            at = entry.next;
        }
    }

    pub fn knows(&self, number: u32) -> bool {
        self.first.get(number) != NONE
    }

    fn add(&mut self, number: u32, name: &Name, modified: u32, is_folder: bool) {
        if number < FIRST_NORMAL {
            return;
        }
        let is_in_left_out = self.left_out.has(name.folder);
        let has_that_name = || LEFT_OUT.iter().any(|n| n.eq_ignore_ascii_case(&name.text));
        if is_folder && (is_in_left_out || has_that_name()) {
            self.left_out.set(number, true);
        }
        if is_in_left_out {
            return;
        }
        let small = query::small(&name.text);
        // The usual letters are cheap to compare in a search.
        let small = if small.eq_ignore_ascii_case(&name.text) {
            ""
        } else {
            &small
        };
        let more = name.text.len() + small.len();
        self.text
            .reserve_exact(step(self.text.len(), self.text.capacity(), more));
        let start = self.text.len();
        self.text.push_str(&name.text);
        self.text.push_str(small);
        let entry = Entry {
            number,
            folder: name.folder,
            next: self.first.get(number),
            start: start.try_into().expect("less than 4 GB of names"),
            modified,
            // Names have at most 255 letters.
            length: name.text.len() as u16,
            small: small.len() as u16 | if is_folder { IS_FOLDER } else { 0 },
        };
        let at = match self.free.pop() {
            Some(at) => {
                self.entries[at as usize] = entry;
                at
            }
            None => {
                let (length, capacity) = (self.entries.len(), self.entries.capacity());
                self.entries.reserve_exact(step(length, capacity, 1));
                self.entries.push(entry);
                length as u32
            }
        };
        self.first.set(number, at);
    }

    /// Fine if it isn't there.
    pub fn remove(&mut self, number: u32) {
        self.left_out.set(number, false);
        let mut at = self.first.get(number);
        self.first.set(number, NONE);
        while at != NONE {
            let next = self.entries[at as usize].next;
            self.release(at);
            at = next;
        }
        self.clean_if_worth_it();
    }

    fn release(&mut self, at: u32) {
        let entry = &mut self.entries[at as usize];
        entry.number = NONE;
        self.garbage += entry.size();
        self.free.push(at);
    }

    fn clean_if_worth_it(&mut self) {
        if self.garbage > WORTH_CLEANING && self.garbage > self.text.len() / 4 {
            self.clean();
        }
    }

    /// Moves all entries together, so that none are free.
    fn close_gaps(&mut self) {
        self.clean();
        let mut places = vec![NONE; self.entries.len()];
        let mut end = 0;
        for (at, place) in places.iter_mut().enumerate() {
            if self.entries[at].number != NONE {
                self.entries[end] = self.entries[at];
                *place = end as u32;
                end += 1;
            }
        }
        self.entries.truncate(end);
        self.entries.shrink_to_fit();
        self.free = vec![];
        let place = |at: u32| places.get(at as usize).copied().unwrap_or(NONE);
        for entry in &mut self.entries {
            entry.next = place(entry.next);
        }
        self.first.change(place);
    }

    /// Writes the names down again without those that are gone, and each only once.
    fn clean(&mut self) {
        let mut text = String::new();
        let mut places = HashMap::new();
        for entry in self.entries.iter_mut().filter(|e| e.number != NONE) {
            let start = entry.start as usize;
            let name = &self.text[start..start + entry.size()];
            entry.start = *places.entry(name).or_insert_with(|| {
                let start = text.len();
                text.reserve_exact(step(start, text.capacity(), name.len()));
                text.push_str(name);
                start as u32
            });
        }
        self.text = text;
        self.garbage = 0;
    }

    /// How many names there are.
    pub fn len(&self) -> usize {
        self.entries.len() - self.free.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The memory it takes, about.
    pub fn bytes(&self) -> usize {
        self.text.capacity()
            + self.entries.capacity() * size_of::<Entry>()
            + self.free.capacity() * 4
            + self.first.bytes()
            + self.left_out.bytes()
    }

    fn name(&self, entry: &Entry) -> &str {
        let start = entry.start as usize;
        &self.text[start..start + usize::from(entry.length)]
    }

    /// In small letters, except for the usual ones from A to Z.
    fn small_name(&self, entry: &Entry) -> &str {
        if entry.small() == 0 {
            return self.name(entry);
        }
        let start = entry.start as usize + usize::from(entry.length);
        &self.text[start..start + entry.small()]
    }

    /// Calls `each` for every folder an entry is in, from the inside out. Returns false if they don't
    /// lead to the root, as with the files Windows hides, or on a damaged drive.
    fn climb<'a>(&'a self, entry: &Entry, mut each: impl FnMut(&'a Entry)) -> bool {
        let mut folder = entry.folder;
        for _ in 0..DEEPEST {
            if folder == ROOT {
                return true;
            }
            let at = self.first.get(folder);
            if at == NONE {
                return false;
            }
            let entry = &self.entries[at as usize];
            each(entry);
            folder = entry.folder;
        }
        false
    }

    /// Finds everything that fits, and returns `most` of it after skipping some.
    pub fn search(&self, query: &Query, order: Order, skip: usize, most: usize) -> Found<'_> {
        let mut found = self.matches(query);
        let total = found.len();
        let end = skip.saturating_add(most).min(total);
        if skip >= end {
            return Found {
                total,
                files: vec![],
            };
        }
        let compare = |a: &u32, b: &u32| self.compare(*a, *b, order);
        if end < total {
            // Only what is asked for has to be in order.
            found.select_nth_unstable_by(end - 1, compare);
            found.truncate(end);
        }
        found.sort_unstable_by(compare);
        let files = found[skip..].iter().map(|at| self.file(*at)).collect();
        Found { total, files }
    }

    fn matches(&self, query: &Query) -> Vec<u32> {
        let threads = (self.entries.len() / WORTH_A_THREAD)
            .min(thread::available_parallelism().map_or(1, usize::from))
            .max(1);
        let size = self.entries.len().div_ceil(threads).max(1);
        let part = |at: usize| {
            let start = at * size;
            let entries = self.entries.iter().enumerate().skip(start).take(size);
            let mut path = String::new();
            entries
                .filter(|(_, entry)| entry.number != NONE && self.fits(entry, query, &mut path))
                .map(|(at, _)| at as u32)
                .collect::<Vec<_>>()
        };
        if threads == 1 {
            return part(0);
        }
        thread::scope(|scope| {
            let parts: Vec<_> = (0..threads)
                .map(|at| scope.spawn(move || part(at)))
                .collect();
            let parts = parts
                .into_iter()
                .map(|p| p.join().expect("a search crashed"));
            parts.flatten().collect()
        })
    }

    /// `path` is only there so that its memory can be used again.
    fn fits(&self, entry: &Entry, query: &Query, path: &mut String) -> bool {
        let name = self.small_name(entry);
        let is_folder = entry.is_folder();
        path.clear();
        let mut fits = |test: &Test| match test {
            Test::Name(text) => query::contains(name, text),
            Test::Pattern(pattern) => query::fits(pattern, name),
            Test::Path(text) => {
                if path.is_empty() {
                    self.write_path(entry, path);
                }
                path.contains(text.as_str())
            }
            Test::Extension(list) => {
                let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
                !is_folder && list.iter().any(|e| e.eq_ignore_ascii_case(extension))
            }
            Test::File => !is_folder,
            Test::Folder => is_folder,
        };
        let all = query
            .terms
            .iter()
            .all(|t| t.any.iter().any(&mut fits) != t.not);
        all && self.climb(entry, |_| {})
    }

    /// The whole path in small letters.
    fn write_path(&self, entry: &Entry, path: &mut String) {
        let mut folders = vec![];
        self.climb(entry, |folder| folders.push(folder));
        path.push_str(&query::small(&self.drive));
        for part in folders.into_iter().rev().chain([entry]) {
            path.push('\\');
            path.push_str(self.small_name(part));
        }
        path.make_ascii_lowercase();
    }

    fn compare(&self, a: u32, b: u32, order: Order) -> Ordering {
        let entry = |at: u32| &self.entries[at as usize];
        let by_name = || {
            let letters = |at| {
                let name = self.small_name(entry(at)).bytes();
                name.map(|letter| letter.to_ascii_lowercase())
            };
            letters(a).cmp(letters(b)).then(a.cmp(&b))
        };
        let by_age = || {
            let modified = |at| entry(at).modified;
            modified(a).cmp(&modified(b)).then(a.cmp(&b))
        };
        match order {
            Order::Name => by_name(),
            Order::NameBackwards => by_name().reverse(),
            Order::OldestFirst => by_age(),
            Order::NewestFirst => by_age().reverse(),
        }
    }

    fn file(&self, at: u32) -> File<'_> {
        let entry = &self.entries[at as usize];
        let mut folders = vec![];
        self.climb(entry, |folder| folders.push(folder));
        let mut folder = self.drive.clone();
        for part in folders.into_iter().rev() {
            folder.push('\\');
            folder.push_str(self.name(part));
        }
        File {
            name: self.name(entry),
            folder,
            is_folder: entry.is_folder(),
            modified: entry.modified,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::{
        disk::{self, Attribute},
        query::parse,
    };

    fn record(folder: u32, name: &str, modified: u32, is_folder: bool) -> Record {
        Record {
            is_folder,
            modified: Some(modified),
            names: vec![Name {
                folder,
                text: name.into(),
            }],
            ..Record::default()
        }
    }

    /// C:\Docs\Tax\Return 2026.PDF and a few more.
    fn index() -> Index {
        let mut index = Index::new("C:");
        for (number, folder, name, modified, is_folder) in [
            (5, 5, ".", 1, true),
            (20, 5, "Docs", 10, true),
            (21, 20, "Tax", 20, true),
            (30, 21, "Return 2026.PDF", 60, false),
            (31, 21, "return 2025.pdf", 50, false),
            (32, 20, "Übung.txt", 40, false),
            (33, 5, "notes.TXT", 30, false),
            (34, 5, "pdf", 35, false),
        ] {
            index.put(number, &record(folder, name, modified, is_folder));
        }
        index
    }

    fn paths(index: &Index, text: &str, order: Order) -> Vec<String> {
        let found = index.search(&parse(text).unwrap(), order, 0, 1000);
        assert_eq!(found.total, found.files.len());
        let path = |f: &File| format!(r"{}\{}", f.folder, f.name);
        found.files.iter().map(path).collect()
    }

    fn newest(index: &Index, text: &str) -> Vec<String> {
        paths(index, text, Order::NewestFirst)
    }

    #[test]
    fn finds_names_and_their_folders() {
        let index = index();
        assert_eq!(
            newest(&index, "return"),
            [
                r"C:\Docs\Tax\Return 2026.PDF",
                r"C:\Docs\Tax\return 2025.pdf"
            ]
        );
        assert_eq!(
            newest(&index, "2026 RETURN"),
            [r"C:\Docs\Tax\Return 2026.PDF"]
        );
        assert_eq!(newest(&index, "übung"), [r"C:\Docs\Übung.txt"]);
        assert_eq!(newest(&index, "ÜB"), [r"C:\Docs\Übung.txt"]);
        assert_eq!(newest(&index, "nothing"), [""; 0]);
        // The end of one name and the start of the next are not a name.
        assert_eq!(newest(&index, "TaxReturn"), [""; 0]);
    }

    #[test]
    fn every_kind_of_test() {
        let index = index();
        assert_eq!(newest(&index, "folder:"), [r"C:\Docs\Tax", r"C:\Docs"]);
        assert_eq!(
            newest(&index, "file: !ext:pdf"),
            [r"C:\Docs\Übung.txt", r"C:\pdf", r"C:\notes.TXT"]
        );
        assert_eq!(
            newest(&index, "ext:pdf;doc !2026"),
            [r"C:\Docs\Tax\return 2025.pdf"]
        );
        assert_eq!(
            newest(&index, "*.txt"),
            [r"C:\Docs\Übung.txt", r"C:\notes.TXT"]
        );
        assert_eq!(
            newest(&index, "notes|übung"),
            [r"C:\Docs\Übung.txt", r"C:\notes.TXT"]
        );
        assert_eq!(newest(&index, r"docs\ü"), [r"C:\Docs\Übung.txt"]);
        assert_eq!(
            newest(&index, r"path:tax"),
            [
                r"C:\Docs\Tax\Return 2026.PDF",
                r"C:\Docs\Tax\return 2025.pdf",
                r"C:\Docs\Tax"
            ]
        );
        assert_eq!(
            newest(&index, r"c:\docs folder:"),
            [r"C:\Docs\Tax", r"C:\Docs"]
        );
    }

    #[test]
    fn sorts_every_way() {
        let index = index();
        let names = |order| -> Vec<String> {
            let found = index.search(&parse("file:").unwrap(), order, 0, 1000);
            found.files.iter().map(|f| f.name.to_string()).collect()
        };
        let by_name = [
            "notes.TXT",
            "pdf",
            "return 2025.pdf",
            "Return 2026.PDF",
            "Übung.txt",
        ];
        assert_eq!(names(Order::Name), by_name);
        assert!(names(Order::NameBackwards).iter().eq(by_name.iter().rev()));
        let by_age = [
            "notes.TXT",
            "pdf",
            "Übung.txt",
            "return 2025.pdf",
            "Return 2026.PDF",
        ];
        assert_eq!(names(Order::OldestFirst), by_age);
        assert!(names(Order::NewestFirst).iter().eq(by_age.iter().rev()));
    }

    #[test]
    fn returns_a_part_and_counts_all() {
        let mut index = index();
        for i in 0..50_000 {
            index.put(100 + i, &record(20, &format!("many {i}"), 1000 + i, false));
        }
        let query = parse("many").unwrap();
        let found = index.search(&query, Order::NewestFirst, 2, 3);
        assert_eq!(found.total, 50_000);
        let names: Vec<_> = found.files.iter().map(|f| f.name).collect();
        assert_eq!(names, ["many 49997", "many 49996", "many 49995"]);
        assert_eq!(index.search(&query, Order::Name, 49_999, 10).files.len(), 1);
        assert_eq!(index.search(&query, Order::Name, 60_000, 10).files.len(), 0);
        assert_eq!(index.search(&query, Order::Name, 0, 0).total, 50_000);
        assert_eq!(
            index.search(&query, Order::Name, 5, usize::MAX).files.len(),
            49_995
        );
    }

    #[test]
    fn renamed_moved_and_deleted_files() {
        let mut index = index();
        let before = index.len();
        index.put(30, &record(20, "Done.pdf", 99, false));
        assert_eq!(newest(&index, "2026"), [""; 0]);
        assert_eq!(newest(&index, "done"), [r"C:\Docs\Done.pdf"]);
        // Everything in a folder moves with it.
        index.put(21, &record(5, "Old", 99, true));
        assert_eq!(newest(&index, "2025"), [r"C:\Old\return 2025.pdf"]);
        assert_eq!(index.len(), before);
        index.remove(31);
        index.remove(31);
        index.remove(9999);
        assert_eq!(newest(&index, "2025"), [""; 0]);
        assert_eq!(index.len(), before - 1);
    }

    #[test]
    fn every_hard_link_is_found_and_goes_away() {
        let mut index = index();
        let mut links = record(20, "link one", 70, false);
        links.names.push(Name {
            folder: 21,
            text: "link two".into(),
        });
        index.put(40, &links);
        assert_eq!(
            paths(&index, "link", Order::Name),
            [r"C:\Docs\link one", r"C:\Docs\Tax\link two"]
        );
        links.names.remove(0);
        index.put(40, &links);
        assert_eq!(newest(&index, "link"), [r"C:\Docs\Tax\link two"]);
        index.remove(40);
        assert_eq!(newest(&index, "link"), [""; 0]);
    }

    /// Years of changes must not make it grow.
    #[test]
    fn the_space_of_old_names_is_used_again() {
        let mut index = index();
        for i in 0..200_000u32 {
            index.put(
                50,
                &record(20, &format!("temporary file number {i}.tmp"), i, false),
            );
        }
        assert_eq!(
            newest(&index, "temporary"),
            [r"C:\Docs\temporary file number 199999.tmp"]
        );
        assert_eq!(newest(&index, "2026"), [r"C:\Docs\Tax\Return 2026.PDF"]);
        assert!(index.bytes() < 1_000_000, "{} bytes", index.bytes());
    }

    /// Programs write to the same few files all day.
    #[test]
    fn a_file_that_only_changes_takes_no_more_space() {
        let mut index = index();
        let (text, garbage) = (index.text.len(), index.garbage);
        for i in 0..1000 {
            index.put(30, &record(21, "Return 2026.PDF", 100 + i, false));
            index.put(21, &record(20, "Tax", 100 + i, true));
        }
        assert_eq!((index.text.len(), index.garbage), (text, garbage));
        let found = index.search(&parse("2026").unwrap(), Order::Name, 0, 1);
        assert_eq!(found.files[0].modified, 1099);
        // Other letters, another folder or another kind is more than that.
        index.put(30, &record(21, "return 2026.PDF", 1, false));
        assert_eq!(newest(&index, "2026"), [r"C:\Docs\Tax\return 2026.PDF"]);
        index.put(30, &record(20, "return 2026.PDF", 1, false));
        assert_eq!(newest(&index, "2026"), [r"C:\Docs\return 2026.PDF"]);
        index.put(30, &record(20, "return 2026.PDF", 1, true));
        assert_eq!(newest(&index, "folder: 2026").len(), 1);
    }

    /// Old names may take a third more space than the ones that are there, at most.
    #[test]
    fn little_space_is_lost_to_old_names() {
        let mut index = index();
        for i in 0..20_000 {
            index.put(
                100 + i,
                &record(20, &format!("one of many files {i}"), i, false),
            );
        }
        index.close_gaps();
        let (before, mut most) = (index.text.len(), 0);
        for i in 0..100_000 {
            index.put(
                100 + i % 20_000,
                &record(20, &format!("one of many files {i}"), i, false),
            );
            most = most.max(index.text.len());
        }
        assert!(most < before * 3 / 2, "{most} instead of {before}");
    }

    #[test]
    fn a_refresh_keeps_the_names() {
        let mut index = index();
        index.refresh(32, &record(21, "ignored", 1000, false));
        assert_eq!(newest(&index, "file:")[0], r"C:\Docs\Übung.txt");
        // Not known yet, so there is nothing to refresh.
        index.refresh(70_000, &record(21, "ignored", 1000, false));
        assert_eq!(index.len(), 7);
    }

    /// A damaged drive can have folders that are in each other.
    #[test]
    fn files_without_a_way_to_the_root_are_left_out() {
        let mut index = index();
        index.put(60, &record(61, "round one", 1, true));
        index.put(61, &record(60, "round two", 1, true));
        index.put(62, &record(9999, "round three", 1, false));
        assert_eq!(newest(&index, "round").len(), 0);
    }

    fn folder(inside: u32, name: &str) -> Record {
        record(inside, name, 5, true)
    }

    #[test]
    fn what_is_in_a_left_out_folder_is_not_kept() {
        let mut index = index();
        index.put(40, &folder(20, "Node_Modules"));
        index.put(41, &folder(40, "package"));
        index.put(42, &record(41, "deep.js", 9, false));
        index.put(43, &record(40, "near.js", 9, false));
        // A file can be in both kinds of folders.
        let mut both = record(41, "both.js", 9, false);
        both.names.push(Name {
            folder: 20,
            text: "both too.js".into(),
        });
        index.put(44, &both);
        assert_eq!(newest(&index, "js"), [r"C:\Docs\both too.js"]);
        assert_eq!(newest(&index, "package"), [""; 0]);
        // The folder itself can still be found, and so can files that are only called that.
        index.put(45, &record(20, "node_modules", 9, false));
        assert_eq!(newest(&index, "file: node_modules").len(), 1);
        assert_eq!(newest(&index, "folder: node_modules").len(), 1);
    }

    #[test]
    fn a_folder_can_come_after_what_is_in_it() {
        let mut index = index();
        index.put(42, &record(41, "deep.js", 9, false));
        index.put(43, &folder(41, "deeper"));
        index.put(41, &folder(40, "package"));
        index.put(40, &folder(20, "node_modules"));
        index.settle([40, 41, 42, 43]);
        assert_eq!(index.len(), 8);
        assert_eq!(newest(&index, "deep"), [""; 0]);
        // It is remembered for what comes later.
        index.put(44, &record(41, "deep too.js", 9, false));
        assert_eq!(newest(&index, "deep"), [""; 0]);
    }

    #[test]
    fn a_folder_that_moves_into_a_left_out_one_takes_everything_along() {
        let mut index = index();
        index.put(40, &folder(5, "node_modules"));
        assert!(!index.put(20, &folder(40, "Docs")));
        index.settle([20]);
        assert_eq!(
            paths(&index, "", Order::Name),
            [r"C:\node_modules", r"C:\notes.TXT", r"C:\pdf"]
        );
        // Its new name can be the reason too.
        index.put(50, &folder(5, "code"));
        index.put(51, &record(50, "main.rs", 9, false));
        index.put(50, &folder(5, ".git"));
        index.settle([50]);
        assert_eq!(newest(&index, "main"), [""; 0]);
    }

    /// Nobody knows then what is in it, so that has to be looked up.
    #[test]
    fn says_when_a_folder_is_not_left_out_anymore() {
        let mut index = index();
        assert!(!index.put(40, &folder(5, "node_modules")));
        assert!(!index.put(41, &folder(40, "package")));
        assert!(!index.put(41, &folder(40, "renamed")));
        assert!(index.put(41, &folder(5, "moved")));
        assert!(!index.put(41, &folder(5, "moved again")));
        assert!(index.put(40, &folder(5, "old modules")));
        // A new file can get the number of a deleted folder.
        index.put(42, &folder(5, ".git"));
        index.remove(42);
        assert!(!index.put(42, &folder(5, "new")));
    }

    /// The numbers of files that are left out must not take space, and neither must capital letters.
    #[test]
    fn a_name_takes_little_memory() {
        let mut index = index();
        for i in 0..100_000u32 {
            let name = format!("A Usual Name {i}.TXT");
            index.put(1000 + i / 10 * 640 + i % 10, &record(20, &name, i, false));
        }
        let each = index.bytes() / index.len();
        assert!(each < 90, "{each} bytes for each name");
        assert_eq!(newest(&index, "usual 99999").len(), 1);
    }

    /// There are thousands of files called `index.js` on some drives.
    #[test]
    fn a_name_that_many_files_have_is_kept_once() {
        let mut index = index();
        let name = |i: u32| ["Read Me First, Please.txt", "Größe ÜBER alles.txt"][i as usize % 2];
        for i in 0..50_000 {
            index.put(100 + i, &record(20, name(i), i, false));
        }
        index.close_gaps();
        let each = index.bytes() / index.len();
        assert!(each < 30, "{each} bytes for each name");
        assert_eq!(
            index
                .search(&parse("über").unwrap(), Order::Name, 0, 1)
                .total,
            25_000
        );
        // One of them goes, and the others stay.
        for i in 0..49_998 {
            index.remove(100 + i);
        }
        index.put(33, &record(5, "new.txt", 1, false));
        assert_eq!(
            newest(&index, "please"),
            [r"C:\Docs\Read Me First, Please.txt"]
        );
        assert_eq!(newest(&index, "ÜBER"), [r"C:\Docs\Größe ÜBER alles.txt"]);
        assert_eq!(newest(&index, "2026"), [r"C:\Docs\Tax\Return 2026.PDF"]);
    }

    /// Windows keeps most of its own files in `WinSxS`, with a second name where they are used.
    #[test]
    fn a_name_outside_is_found_when_the_other_is_in_a_folder_that_is_left_out() {
        let mut table = vec![vec![0; 1024]; 32];
        table[0] = disk::record(false, &[Attribute::Contents(0, 32 * 1024, &[(8, 4)])]);
        table[24] = disk::record(true, &[Attribute::Name(5, 1, "WinSxS")]);
        table[25] = disk::record(true, &[Attribute::Name(5, 1, "System32")]);
        let new_year = 134_117_424_000_000_000;
        table[26] = disk::record(
            false,
            &[
                Attribute::Modified(new_year),
                Attribute::NamesElsewhere(&[27]),
                Attribute::Name(24, 1, "clock.dll"),
            ],
        );
        table[27] = disk::record(false, &[Attribute::Name(25, 1, "clock.dll")]);
        disk::belongs_to(&mut table[27], 26);
        let mut bytes = disk::first_sector(8, -10, 4);
        bytes.resize(4 * 4096, 0);
        bytes.extend(table.concat());

        let index = Index::read("C:", &mut Cursor::new(bytes)).unwrap();
        let found = index.search(&parse("clock").unwrap(), Order::Name, 0, 9);
        assert_eq!(
            paths(&index, "clock", Order::Name),
            [r"C:\System32\clock.dll"]
        );
        assert_eq!(found.files[0].modified, 1_767_268_800);
    }

    #[test]
    fn reads_a_drive() {
        let mut table = vec![vec![0; 1024]; 32];
        table[0] = disk::record(
            false,
            &[
                Attribute::Modified(0),
                Attribute::Name(5, 3, "$MFT"),
                Attribute::Contents(0, 32 * 1024, &[(8, 4)]),
            ],
        );
        table[5] = disk::record(true, &[Attribute::Name(5, 3, ".")]);
        table[11] = disk::record(true, &[Attribute::Name(5, 3, "$Extend")]);
        table[24] = disk::record(false, &[Attribute::Name(11, 3, "$UsnJrnl")]);
        table[25] = disk::record(true, &[Attribute::Name(5, 3, "Docs")]);
        // The names of this one didn't fit, and are in the records before and after it.
        table[26] = disk::record(false, &[Attribute::Name(25, 1, "far one")]);
        disk::belongs_to(&mut table[26], 27);
        let new_year = 134_117_424_000_000_000;
        table[27] = disk::record(false, &[Attribute::Modified(new_year)]);
        table[28] = disk::record(false, &[Attribute::Name(5, 1, "far two")]);
        disk::belongs_to(&mut table[28], 27);
        // Its folder comes later in the table.
        table[23] = disk::record(false, &[Attribute::Name(30, 3, "left.js")]);
        table[30] = disk::record(true, &[Attribute::Name(25, 1, "node_modules")]);
        // Damaged: there is no such file.
        table[29] = disk::record(false, &[Attribute::Name(5, 1, "far away")]);
        disk::belongs_to(&mut table[29], 4_000_000_000);
        let mut bytes = disk::first_sector(8, -10, 4);
        bytes.resize(4 * 4096, 0);
        bytes.extend(table.concat());

        let index = Index::read("D:", &mut Cursor::new(bytes)).unwrap();
        assert_eq!(
            paths(&index, "far", Order::Name),
            [r"D:\Docs\far one", r"D:\far two"]
        );
        let far = index.search(&parse("far").unwrap(), Order::Name, 0, 9);
        assert_eq!(far.files[0].modified, 1_767_268_800);
        assert!(!far.files[0].is_folder);
        // Windows' own hidden files are not for anybody.
        assert_eq!(paths(&index, "", Order::Name).len(), 4);
        assert_eq!(index.len(), 5);
        assert!(Index::read("D:", &mut Cursor::new(vec![0; 9999])).is_err());
    }
}
