//! The questions and answers of Everything, as launchers send and expect them. The layout is from
//! `everything_ipc.h`, which voidtools publishes under the MIT license.

use crate::{
    index::{File, Found, Index, Order},
    query,
};

/// The numbers before the text: window, number for the answer, flags, offset, most, wanted, sort.
const QUESTION_HEADER: usize = 7 * 4;
const LIST_HEADER: usize = 5 * 4;
const ITEM: usize = 2 * 4;

const IS_FOLDER: u32 = 1;

// What can be asked for about every file.
const NAME: u32 = 1;
const FOLDER: u32 = 2;
const WHOLE_PATH: u32 = 4;
const MODIFIED: u32 = 0x40;

/// From 1601, where Windows' time begins, to 1970.
const TO_1970: u64 = 11_644_473_600;

/// Answers a question (`EVERYTHING_IPC_QUERY2`) with a list (`EVERYTHING_IPC_LIST2`). Returns `None`
/// if it isn't a question.
pub fn answer(index: &Index, question: &[u8]) -> Option<Vec<u8>> {
    let text = question.get(QUESTION_HEADER..)?;
    let number = |at: usize| number(question, at * 4);
    let (flags, skip, most) = (number(2)?, number(3)?, number(4)?);
    let given = number(5)? & (NAME | FOLDER | WHOLE_PATH | MODIFIED);
    let (order, sort) = match number(6)? {
        2 => (Order::NameBackwards, 2),
        13 => (Order::OldestFirst, 13),
        14 => (Order::NewestFirst, 14),
        _ => (Order::Name, 1),
    };
    let letters = text
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]));
    let text: Vec<u16> = letters.take_while(|letter| *letter != 0).collect();
    let query = query::parse(&String::from_utf16_lossy(&text)).filter(|_| flags == 0);
    let found = match query {
        Some(query) => index.search(&query, order, skip as usize, most as usize),
        None => Found {
            total: 0,
            files: vec![],
        },
    };

    let mut list = vec![];
    for number in [
        found.total as u32,
        found.files.len() as u32,
        skip,
        given,
        sort,
    ] {
        put(&mut list, number);
    }
    let mut at = LIST_HEADER + found.files.len() * ITEM;
    let mut data = vec![];
    for file in &found.files {
        put(&mut list, if file.is_folder { IS_FOLDER } else { 0 });
        put(&mut list, at as u32);
        let before = data.len();
        write_file(&mut data, file, given);
        at += data.len() - before;
    }
    list.append(&mut data);
    Some(list)
}

fn write_file(data: &mut Vec<u8>, file: &File, given: u32) {
    if given & NAME != 0 {
        put_text(data, file.name);
    }
    if given & FOLDER != 0 {
        put_text(data, &file.folder);
    }
    if given & WHOLE_PATH != 0 {
        put_text(data, &format!(r"{}\{}", file.folder, file.name));
    }
    if given & MODIFIED != 0 {
        let time = (u64::from(file.modified) + TO_1970) * 10_000_000;
        data.extend(time.to_le_bytes());
    }
}

fn put(bytes: &mut Vec<u8>, number: u32) {
    bytes.extend(number.to_le_bytes());
}

/// The number of letters, the letters, and a zero that isn't counted.
fn put_text(bytes: &mut Vec<u8>, text: &str) {
    put(bytes, text.encode_utf16().count() as u32);
    bytes.extend(text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Whether this is long enough to be a question. Everything else about it can be answered.
pub fn is_question(bytes: &[u8]) -> bool {
    bytes.len() >= QUESTION_HEADER
}

/// The window that wants the answer, and the number it wants to see on it.
pub fn reply_to(question: &[u8]) -> Option<(u32, u32)> {
    Some((number(question, 0)?, number(question, 4)?))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::ntfs::{Name, Record};

    pub fn index() -> Index {
        let mut index = Index::new("C:");
        for (number, folder, name, modified, is_folder) in [
            (20, 5, "Docs", 10, true),
            (30, 20, "Übung 1.txt", 1_767_268_800, false),
            (31, 20, "übung 2.txt", 50, false),
            (32, 5, "übung 3", 70, true),
        ] {
            let names = vec![Name {
                folder,
                text: name.into(),
            }];
            let record = Record {
                is_folder,
                modified: Some(modified),
                names,
                ..Record::default()
            };
            index.put(number, &record);
        }
        index
    }

    /// Flags, offset, most, wanted, sort. The way Vicinae writes it.
    pub fn question(text: &str, numbers: [u32; 5]) -> Vec<u8> {
        let mut bytes = vec![];
        for number in [0x1234, 0x5678].into_iter().chain(numbers) {
            bytes.extend(u32::to_le_bytes(number));
        }
        bytes.extend(text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        bytes
    }

    pub fn number(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    /// Reads a text and returns where the next thing starts.
    pub fn text(bytes: &[u8], at: usize) -> (String, usize) {
        let length = number(bytes, at) as usize;
        let end = at + 4 + length * 2;
        let letters = bytes[at + 4..end].chunks(2);
        let letters: Vec<_> = letters.map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(bytes[end..end + 2], [0, 0], "ends in a zero");
        (String::from_utf16(&letters).unwrap(), end + 2)
    }

    #[test]
    fn answers_vicinae() {
        let list = answer(&index(), &question("übung", [0, 0, 50, 4, 14])).unwrap();
        let header: Vec<_> = (0..5).map(|i| number(&list, i * 4)).collect();
        assert_eq!(header, [3, 3, 0, 4, 14], "total, here, offset, given, sort");
        let items: Vec<_> = (0..3)
            .map(|i| {
                (
                    number(&list, 20 + i * 8),
                    text(&list, number(&list, 24 + i * 8) as usize).0,
                )
            })
            .collect();
        let expected = [
            (0, r"C:\Docs\Übung 1.txt"),
            (1, r"C:\übung 3"),
            (0, r"C:\Docs\übung 2.txt"),
        ];
        assert_eq!(items, expected.map(|(f, p)| (f, p.to_string())));
    }

    #[test]
    fn gives_every_part_in_order() {
        let list = answer(&index(), &question("1.txt", [0, 0, 50, 0x47, 1])).unwrap();
        assert_eq!(number(&list, 12), 0x47);
        let at = number(&list, 24) as usize;
        let (name, at) = text(&list, at);
        let (folder, at) = text(&list, at);
        let (path, at) = text(&list, at);
        assert_eq!(name, "Übung 1.txt");
        assert_eq!(folder, r"C:\Docs");
        assert_eq!(path, r"C:\Docs\Übung 1.txt");
        let time = u64::from_le_bytes(list[at..at + 8].try_into().unwrap());
        assert_eq!(time, 134_117_424_000_000_000);
        assert_eq!(list.len(), at + 8);
    }

    #[test]
    fn sorts_and_skips() {
        let sorted = |sort| {
            let list = answer(&index(), &question("übung", [0, 1, 1, 1, sort])).unwrap();
            assert_eq!(
                [number(&list, 0), number(&list, 4), number(&list, 8)],
                [3, 1, 1]
            );
            let name = text(&list, number(&list, 24) as usize).0;
            (number(&list, 16), name)
        };
        assert_eq!(sorted(1), (1, "übung 2.txt".into()));
        assert_eq!(sorted(13), (13, "übung 3".into()));
        // By size, which we don't know. The answer says how it is really sorted.
        assert_eq!(sorted(5), (1, "übung 2.txt".into()));
    }

    /// What we can't give is left out, and the answer says so.
    #[test]
    fn says_what_it_does_not_give() {
        let list = answer(&index(), &question("1.txt", [0, 0, 50, 0x11, 1])).unwrap();
        assert_eq!(number(&list, 12), 1);
    }

    #[test]
    fn what_we_do_not_know_finds_nothing() {
        // Capitals matter, whole words, and regular expressions.
        for flags in [1, 2, 8] {
            let list = answer(&index(), &question("übung", [flags, 0, 50, 4, 14])).unwrap();
            assert_eq!((number(&list, 0), list.len()), (0, 20));
        }
        let list = answer(&index(), &question("size:>1mb", [0, 0, 50, 4, 14])).unwrap();
        assert_eq!(number(&list, 0), 0);
        let list = answer(&index(), &question("übung", [0, 0, 0, 4, 14])).unwrap();
        assert_eq!((number(&list, 0), number(&list, 4), list.len()), (3, 0, 20));
    }

    #[test]
    fn broken_questions_get_no_answer() {
        let good = question("übung", [0, 0, 50, 4, 14]);
        for length in 0..28 {
            assert_eq!(answer(&index(), &good[..length]), None, "{length}");
            assert!(!is_question(&good[..length]));
        }
        // The zero at the end is missing, or half of a letter.
        assert!(answer(&index(), &good[..good.len() - 2]).is_some());
        assert!(answer(&index(), &good[..good.len() - 1]).is_some());
    }

    #[test]
    fn finds_who_asked() {
        assert_eq!(reply_to(&question("a", [0; 5])), Some((0x1234, 0x5678)));
        assert_eq!(reply_to(&[0; 7]), None);
    }
}
