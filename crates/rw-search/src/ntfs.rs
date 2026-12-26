//! Understands the parts of an NTFS drive that names and dates are in. Only looks at bytes.
//!
//! Microsoft documents the outline (`FILE_RECORD_SEGMENT_HEADER`, `ATTRIBUTE_RECORD_HEADER`,
//! `FILE_NAME`), the rest is from the documentation of the Linux NTFS project.

/// Where things are, from the drive's first sector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub cluster_size: u64,
    pub record_size: usize,
    /// The byte the file table starts at.
    pub table: u64,
}

/// A stretch of a file: where it starts on the drive, and how long it is. In clusters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    /// The first cluster of the file this holds.
    pub first: u64,
    pub start: u64,
    pub length: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    /// The number of the folder it is in.
    pub folder: u32,
    pub text: String,
}

/// One record of the file table: a file, a folder, or more about one that didn't fit in its own.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Record {
    /// The record this one belongs to, if it isn't its own.
    pub belongs_to: Option<u32>,
    pub is_folder: bool,
    /// In seconds since 1970.
    pub modified: Option<u32>,
    /// More than one if the file has hard links.
    pub names: Vec<Name>,
    /// Records with more names of this file. They say themselves that they belong to it.
    pub names_in: Vec<u32>,
    /// Whether there may be more names than this record says.
    pub names_unknown: bool,
    /// Where the contents are, if they aren't in the record itself.
    pub runs: Vec<Run>,
    /// The size of the contents in bytes, in the record where they begin.
    pub size: Option<u64>,
}

const SECTOR: usize = 512;
/// From 1601, where Windows' time begins, to 1970.
const TO_1970: u64 = 11_644_473_600;

const MODIFIED: u32 = 0x10;
const LIST: u32 = 0x20;
const NAME: u32 = 0x30;
const CONTENTS: u32 = 0x80;
const END: u32 = 0xffff_ffff;
const SHORT_NAME: u8 = 2;

/// Returns `None` if this isn't an NTFS drive.
pub fn layout(sector: &[u8]) -> Option<Layout> {
    if sector.get(3..11)? != b"NTFS    " {
        return None;
    }
    let sector_size = u64::from(u16_at(sector, 0x0b)?);
    let cluster_size = match *sector.get(0x0d)? as i8 {
        sectors @ 1.. => sector_size * sectors as u64,
        power => sector_size.checked_shl(u32::from(power.unsigned_abs()))?,
    };
    let record_size = match *sector.get(0x40)? as i8 {
        clusters @ 1.. => cluster_size * clusters as u64,
        power => 1u64.checked_shl(u32::from(power.unsigned_abs()))?,
    };
    let table = u64_at(sector, 0x30)?.checked_mul(cluster_size)?;
    let sizes_make_sense = (512..=4096).contains(&sector_size)
        && sector_size.is_power_of_two()
        && (512..=2 << 20).contains(&cluster_size)
        && *sector.get(0x0d)? != 0
        && (1024..=65_536).contains(&record_size)
        && record_size.is_power_of_two();
    sizes_make_sense.then_some(Layout {
        cluster_size,
        record_size: record_size as usize,
        table,
    })
}

/// Returns `None` for a record that is unused, damaged, or was only half written.
pub fn record(bytes: &mut [u8]) -> Option<Record> {
    if bytes.get(..4)? != b"FILE" || !put_back(bytes)? {
        return None;
    }
    whole_record(bytes)
}

/// Like `record`, for one that Windows itself hands out, which can be put back together already.
pub fn record_from_windows(bytes: &mut [u8]) -> Option<Record> {
    if bytes.get(..4)? != b"FILE" {
        return None;
    }
    put_back(bytes)?;
    whole_record(bytes)
}

fn whole_record(bytes: &[u8]) -> Option<Record> {
    let flags = u16_at(bytes, 0x16)?;
    if flags & 1 == 0 {
        return None;
    }
    let mut record = Record {
        belongs_to: match number(bytes, 0x20)? {
            0 if u64_at(bytes, 0x20)? == 0 => None,
            other => Some(other),
        },
        is_folder: flags & 2 != 0,
        ..Record::default()
    };
    let mut at = usize::from(u16_at(bytes, 0x14)?);
    loop {
        let kind = u32_at(bytes, at)?;
        if kind == END {
            return Some(record);
        }
        let length = u32_at(bytes, at + 4)? as usize;
        if length < 24 {
            return None;
        }
        let attribute = bytes.get(at..at.checked_add(length)?)?;
        read_attribute(kind, attribute, &mut record)?;
        at += length;
    }
}

fn read_attribute(kind: u32, attribute: &[u8], record: &mut Record) -> Option<()> {
    let is_outside = attribute[8] != 0;
    // Contents with a name are extra ones, such as the note that a file came from the internet.
    let has_name = attribute[9] != 0;
    match kind {
        MODIFIED if !is_outside => {
            record.modified = Some(seconds(u64_at(inside(attribute)?, 8)?));
        }
        LIST if is_outside => record.names_unknown = true,
        LIST => {
            let mut list = inside(attribute)?;
            while !list.is_empty() {
                let length = usize::from(u16_at(list, 4)?);
                let other = number(list, 0x10)?;
                if u32_at(list, 0)? == NAME && !record.names_in.contains(&other) {
                    record.names_in.push(other);
                }
                // An entry without a length would never end.
                list = list.get(length.max(0x18)..)?;
            }
        }
        NAME if !is_outside => {
            let content = inside(attribute)?;
            if *content.get(0x41)? != SHORT_NAME {
                let length = usize::from(*content.get(0x40)?) * 2;
                record.names.push(Name {
                    folder: number(content, 0)?,
                    text: text(content.get(0x42..0x42 + length)?),
                });
            }
        }
        CONTENTS if is_outside && !has_name => {
            let first = u64_at(attribute, 0x10)?;
            if first == 0 {
                record.size = Some(u64_at(attribute, 0x30)?);
            }
            read_runs(attribute, first, &mut record.runs)?;
        }
        _ => {}
    }
    Some(())
}

fn text(letters: &[u8]) -> String {
    let letters = letters.chunks_exact(2);
    char::decode_utf16(letters.map(|c| u16::from_le_bytes([c[0], c[1]])))
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// The content of an attribute that is in the record itself.
fn inside(attribute: &[u8]) -> Option<&[u8]> {
    let length = u32_at(attribute, 0x10)? as usize;
    let start = usize::from(u16_at(attribute, 0x14)?);
    attribute.get(start..start.checked_add(length)?)
}

/// Each run is one byte with the sizes of the two numbers that follow: the length, and the distance
/// from the start of the last run. Without a distance it is a hole, which is not on the drive.
fn read_runs(attribute: &[u8], mut first: u64, runs: &mut Vec<Run>) -> Option<()> {
    let mut at = usize::from(u16_at(attribute, 0x20)?);
    let mut start = 0u64;
    loop {
        let sizes = *attribute.get(at)?;
        if sizes == 0 {
            return Some(());
        }
        let (for_length, for_distance) = (usize::from(sizes & 15), usize::from(sizes >> 4));
        at += 1;
        let length = signed(attribute.get(at..at + for_length)?)? as u64;
        at += for_length;
        let distance = signed(attribute.get(at..at + for_distance)?)?;
        at += for_distance;
        if for_distance > 0 {
            start = start.checked_add_signed(distance)?;
            runs.push(Run {
                first,
                start,
                length,
            });
        }
        first = first.checked_add(length)?;
    }
}

/// A number of up to eight bytes that can be negative.
fn signed(bytes: &[u8]) -> Option<i64> {
    let mut full = match bytes.last() {
        Some(last) if last & 0x80 != 0 => [0xff; 8],
        _ => [0; 8],
    };
    full.get_mut(..bytes.len())?.copy_from_slice(bytes);
    Some(i64::from_le_bytes(full))
}

/// The last two bytes of every sector were replaced by a mark. Puts them back, or changes nothing and
/// returns false if a mark is wrong.
fn put_back(bytes: &mut [u8]) -> Option<bool> {
    let at = usize::from(u16_at(bytes, 4)?);
    let count = usize::from(u16_at(bytes, 6)?);
    if count != bytes.len() / SECTOR + 1 {
        return Some(false);
    }
    let list = bytes.get(at..at + count * 2)?.to_vec();
    let (mark, real) = list.split_at(2);
    if bytes.chunks_exact(SECTOR).any(|s| !s.ends_with(mark)) {
        return Some(false);
    }
    for (sector, real) in bytes.chunks_exact_mut(SECTOR).zip(real.chunks_exact(2)) {
        sector[SECTOR - 2..].copy_from_slice(real);
    }
    Some(true)
}

/// All names of a file, from Windows' own answer (`FILE_LINKS_INFORMATION`). Returns `None` if it is
/// damaged, so that no name is missing without anybody noticing.
pub fn links(answer: &[u8]) -> Option<Vec<Name>> {
    let count = u32_at(answer, 4)?;
    let mut names = vec![];
    let mut rest = answer.get(8..)?;
    for at in 0..count {
        let length = u32_at(rest, 16)? as usize;
        let end = length.checked_mul(2)?.checked_add(20)?;
        names.push(Name {
            folder: number(rest, 8)?,
            text: text(rest.get(20..end)?),
        });
        if at + 1 < count {
            let next = u32_at(rest, 0)? as usize;
            // Otherwise a damaged answer could lead back to the same name for ever.
            rest = rest.get(next..).filter(|_| next >= end)?;
        }
    }
    Some(names)
}

/// The numbers of what is in a folder, from Windows' answer (`FILE_ID_BOTH_DIR_INFO`).
pub fn children(answer: &[u8]) -> Option<Vec<u32>> {
    let mut numbers = vec![];
    let mut rest = answer;
    loop {
        let length = u32_at(rest, 60)? as usize;
        let name = text(rest.get(104..length.checked_add(104)?)?);
        // The folder itself, and the one it is in
        if name != "." && name != ".." {
            numbers.push(number(rest, 96)?);
        }
        let next = u32_at(rest, 0)? as usize;
        if next == 0 {
            return Some(numbers);
        }
        // Otherwise a damaged answer could go on for ever.
        rest = rest.get(next..).filter(|_| next >= 104 + length)?;
    }
}

/// Windows' time, in steps of 100 nanoseconds since 1601, as seconds since 1970.
pub fn seconds(time: u64) -> u32 {
    let seconds = (time / 10_000_000).saturating_sub(TO_1970);
    seconds.try_into().unwrap_or(u32::MAX)
}

/// The number of another record. How often that one was used before is stored behind it.
pub(crate) fn number(bytes: &[u8], at: usize) -> Option<u32> {
    (u64_at(bytes, at)? & 0xffff_ffff_ffff).try_into().ok()
}

fn array<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

pub(crate) fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    array(bytes, at).map(u16::from_le_bytes)
}

pub(crate) fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    array(bytes, at).map(u32::from_le_bytes)
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    array(bytes, at).map(u64::from_le_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::{self, Attribute};

    const NOON: u64 = 134_117_424_000_000_000; // 2026-01-01 12:00 UTC

    fn read(mut bytes: Vec<u8>) -> Option<Record> {
        record(&mut bytes)
    }

    #[test]
    fn finds_the_table() {
        let found = layout(&disk::first_sector(8, -10, 786_432)).unwrap();
        let expected = Layout {
            cluster_size: 4096,
            record_size: 1024,
            table: 786_432 * 4096,
        };
        assert_eq!(found, expected);
    }

    /// Sizes that don't fit the usual way are stored as powers of two.
    #[test]
    fn understands_large_clusters_and_records() {
        assert_eq!(
            layout(&disk::first_sector(-10, 1, 4)),
            None,
            "a record of 512 KB"
        );
        let found = layout(&disk::first_sector(-8, -12, 4)).unwrap();
        assert_eq!((found.cluster_size, found.record_size), (131_072, 4096));
        let found = layout(&disk::first_sector(8, 1, 4)).unwrap();
        assert_eq!(found.record_size, 4096);
    }

    #[test]
    fn other_drives_are_refused() {
        let mut sector = disk::first_sector(8, -10, 4);
        sector[3] = b'X';
        assert_eq!(layout(&sector), None);
        assert_eq!(layout(&[]), None);
        assert_eq!(layout(&disk::first_sector(0, -10, 4)), None);
        assert_eq!(layout(&disk::first_sector(8, -10, u64::MAX)), None);
    }

    #[test]
    fn reads_a_file() {
        let found = read(disk::record(
            false,
            &[
                Attribute::Modified(NOON),
                Attribute::Name(5, 0, "Übung – 图.txt"),
            ],
        ))
        .unwrap();
        assert_eq!(found.belongs_to, None);
        assert!(!found.is_folder);
        assert_eq!(found.modified, Some(1_767_268_800));
        let name = Name {
            folder: 5,
            text: "Übung – 图.txt".into(),
        };
        assert_eq!(found.names, [name]);
    }

    #[test]
    fn reads_a_folder_and_every_hard_link() {
        let found = read(disk::record(
            true,
            &[Attribute::Name(5, 1, "one"), Attribute::Name(77, 3, "two")],
        ))
        .unwrap();
        assert!(found.is_folder);
        let names: Vec<_> = found.names.iter().map(|n| (n.folder, &*n.text)).collect();
        assert_eq!(names, [(5, "one"), (77, "two")]);
    }

    /// Windows can keep a second, short name such as PROGRA~1 for old programs.
    #[test]
    fn short_names_are_left_out() {
        let found = read(disk::record(
            true,
            &[
                Attribute::Name(5, 2, "PROGRA~1"),
                Attribute::Name(5, 1, "Program Files"),
            ],
        ))
        .unwrap();
        assert_eq!(found.names.len(), 1);
        assert_eq!(found.names[0].text, "Program Files");
    }

    #[test]
    fn a_record_can_belong_to_another() {
        let mut bytes = disk::record(false, &[Attribute::Name(5, 1, "far away")]);
        disk::belongs_to(&mut bytes, 1234);
        assert_eq!(read(bytes).unwrap().belongs_to, Some(1234));
    }

    #[test]
    fn deleted_files_are_left_out() {
        let mut bytes = disk::record(false, &[Attribute::Name(5, 1, "gone")]);
        bytes[0x16] = 0;
        assert_eq!(read(bytes), None);
    }

    /// Every sector ends in a mark. If they differ, the power went out halfway through writing.
    #[test]
    fn half_written_records_are_left_out() {
        let mut bytes = disk::record(false, &[Attribute::Name(5, 1, "half")]);
        bytes[1022] ^= 1;
        assert_eq!(read(bytes), None);
    }

    /// The marks take the place of real bytes, which are kept at the start of the record.
    #[test]
    fn the_bytes_under_the_marks_come_back() {
        let long = "x".repeat(250);
        let found = read(disk::record(false, &[Attribute::Name(5, 1, &long)])).unwrap();
        assert_eq!(found.names[0].text, long);
    }

    #[test]
    fn names_that_did_not_fit() {
        let found = read(disk::record(
            false,
            &[
                Attribute::NamesElsewhere(&[70, 71, 70]),
                Attribute::Name(5, 1, "here"),
            ],
        ))
        .unwrap();
        assert_eq!(found.names_in, [70, 71]);
        assert!(!found.names_unknown);
        let found = read(disk::record(false, &[Attribute::ListElsewhere])).unwrap();
        assert!(found.names_unknown);
        assert_eq!(
            (found.runs.len(), found.size),
            (0, None),
            "not the contents"
        );
    }

    /// Windows has the marks replaced in memory, but not everywhere.
    #[test]
    fn records_from_windows_can_be_whole_already() {
        let long = "x".repeat(250);
        let marked = disk::record(false, &[Attribute::Name(5, 1, &long)]);
        let mut whole = marked.clone();
        for sector in 0..2 {
            let real = [whole[0x32 + sector * 2], whole[0x33 + sector * 2]];
            whole[sector * 512 + 510..][..2].copy_from_slice(&real);
        }
        for mut bytes in [marked, whole] {
            let found = record_from_windows(&mut bytes).unwrap();
            assert_eq!(found.names[0].text, long);
        }
        assert_eq!(record_from_windows(&mut [0; 1024]), None);
        assert_eq!(record_from_windows(&mut []), None);
    }

    #[test]
    fn reads_all_names_windows_gives() {
        let answer = disk::links(&[(5, "one"), (77, "Übung – 图"), (5, "three")]);
        let found = links(&answer).unwrap();
        let found: Vec<_> = found.iter().map(|n| (n.folder, &*n.text)).collect();
        assert_eq!(found, [(5, "one"), (77, "Übung – 图"), (5, "three")]);
        assert_eq!(links(&disk::links(&[])), Some(vec![]));
        for length in 0..answer.len() {
            assert_eq!(links(&answer[..length]), None, "{length}");
        }
        for place in 0..answer.len() {
            for value in [0, 1, 0x7f, 0xff] {
                let mut answer = answer.clone();
                answer[place] = value;
                let _ = links(&answer);
            }
        }
    }

    #[test]
    fn finds_where_the_contents_are() {
        let runs = [(0x30, 0x12_3456), (0x100, 0x20), (0x1_0000, 0x7fff_ffff)];
        let found = read(disk::record(false, &[Attribute::Contents(0, 999, &runs)])).unwrap();
        let expected = [
            Run {
                first: 0,
                start: 0x12_3456,
                length: 0x30,
            },
            Run {
                first: 0x30,
                start: 0x20,
                length: 0x100,
            },
            Run {
                first: 0x130,
                start: 0x7fff_ffff,
                length: 0x1_0000,
            },
        ];
        assert_eq!(found.runs, expected);
        assert_eq!(found.size, Some(999));
    }

    #[test]
    fn later_parts_of_the_contents_say_where_they_belong() {
        let found = read(disk::record(
            false,
            &[Attribute::Contents(500, 999, &[(1, 9)])],
        ))
        .unwrap();
        assert_eq!(found.runs[0].first, 500);
        assert_eq!(found.size, None);
    }

    /// The drive may be damaged, and this runs with full rights. So nothing in it may cause a crash.
    #[test]
    fn damage_never_causes_a_crash() {
        let good = disk::record(
            true,
            &[
                Attribute::Modified(NOON),
                Attribute::Name(5, 1, "some name"),
                Attribute::Contents(0, 5000, &[(3, 9), (4, 2)]),
            ],
        );
        // Outside the marks, so that the damage gets past them.
        for place in (0..400).filter(|i| i % 512 < 510) {
            for value in [0, 1, 2, 7, 0x7f, 0x80, 0xff] {
                let mut bytes = good.clone();
                bytes[place] = value;
                let _ = read(bytes);
            }
        }
        for length in 0..good.len() {
            let _ = read(good[..length].to_vec());
        }
        for place in 0..512 {
            for value in [0, 1, 0x7f, 0x80, 0xff] {
                let mut sector = disk::first_sector(8, -10, 4);
                sector[place] = value;
                let _ = layout(&sector);
            }
        }
    }

    #[test]
    fn times_outside_the_range_are_cut_off() {
        assert_eq!(seconds(0), 0);
        assert_eq!(seconds(NOON), 1_767_268_800);
        assert_eq!(seconds(u64::MAX), u32::MAX);
    }

    /// `FILE_ID_BOTH_DIR_INFO`: where the next one starts, and at 96 the number of the file.
    #[test]
    fn reads_what_is_in_a_folder() {
        let list = |files: &[(u64, &str)]| {
            let mut list = vec![];
            for (at, (id, name)) in files.iter().enumerate() {
                let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
                let mut entry = vec![0; 104];
                entry[60..64].copy_from_slice(&(name.len() as u32).to_le_bytes());
                entry[96..104].copy_from_slice(&id.to_le_bytes());
                entry.extend(name);
                entry.resize(entry.len().next_multiple_of(8), 0);
                let next = if at + 1 < files.len() { entry.len() } else { 0 };
                entry[..4].copy_from_slice(&(next as u32).to_le_bytes());
                list.extend(entry);
            }
            list
        };
        // Windows also lists the folder itself and the one it is in.
        let used_before = 7 << 48;
        let answer = list(&[
            (20, "."),
            (5, ".."),
            (used_before | 40, "one"),
            (41, "..two"),
        ]);
        assert_eq!(children(&answer), Some(vec![40, 41]));
        for length in 0..answer.len() {
            children(&answer[..length]);
        }
        for place in 0..answer.len() {
            for value in [0, 1, 0x7f, 0xff] {
                let mut answer = answer.clone();
                answer[place] = value;
                children(&answer);
            }
        }
    }
}
