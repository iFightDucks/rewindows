//! Reads the file table from the drive.

use std::io::{self, Read, Seek, SeekFrom};

use crate::ntfs::{self, Record};

/// A drive only gives whole sectors, and none are larger than this.
const LARGEST_SECTOR: usize = 4096;
/// How much is read at a time.
const PIECE: u64 = 1 << 20;

/// Calls `each` for every record that is in use, with its number.
pub fn read(drive: &mut (impl Read + Seek), mut each: impl FnMut(u32, Record)) -> io::Result<()> {
    let mut bytes = vec![0; LARGEST_SECTOR];
    drive.seek(SeekFrom::Start(0))?;
    drive.read_exact(&mut bytes)?;
    let layout = ntfs::layout(&bytes).ok_or_else(|| wrong("this is not an NTFS drive".into()))?;

    // The table is a file like any other, and its own record is the first one in it.
    bytes.resize(layout.record_size.max(LARGEST_SECTOR), 0);
    drive.seek(SeekFrom::Start(layout.table))?;
    drive.read_exact(&mut bytes)?;
    let itself = ntfs::record(&mut bytes[..layout.record_size]);
    let Some((size, mut runs)) = itself.and_then(|r| Some((r.size?, r.runs))) else {
        return Err(wrong("the file table can't be read".into()));
    };

    let mut number = 0;
    let mut done = 0;
    let mut waiting = vec![];
    while done < size {
        let cluster = done / layout.cluster_size;
        let run = runs
            .iter()
            .find(|r| (r.first..r.first.saturating_add(r.length)).contains(&cluster));
        let Some(run) = run else {
            return Err(wrong(format!(
                "only {done} of the {size} bytes of the file table could be found"
            )));
        };
        let skipped = cluster - run.first;
        let length = (run.length - skipped)
            .saturating_mul(layout.cluster_size)
            .min(PIECE.next_multiple_of(layout.cluster_size));
        let place = (run.start + skipped)
            .checked_mul(layout.cluster_size)
            .ok_or_else(|| wrong("the file table is damaged".into()))?;
        drive.seek(SeekFrom::Start(place))?;
        let old = waiting.len();
        waiting.resize(old + length as usize, 0);
        drive.read_exact(&mut waiting[old..])?;
        // Clusters are given out whole, so what is behind the end is old.
        waiting.truncate(old + (size - done).min(length) as usize);
        done += length;

        // A record can be larger than a cluster, and then the rest of it is in the next piece.
        let mut records = waiting.chunks_exact_mut(layout.record_size);
        for bytes in &mut records {
            if let Some(record) = ntfs::record(bytes) {
                if record.belongs_to == Some(0) {
                    runs.extend(&record.runs);
                }
                each(number, record);
            }
            number += 1;
        }
        waiting = records.into_remainder().to_vec();
    }
    Ok(())
}

fn wrong(text: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::disk::{self, Attribute};

    const CLUSTER: usize = 4096;

    /// A drive with this first sector and these clusters.
    fn drive(clusters: &[(usize, Vec<u8>)]) -> Cursor<Vec<u8>> {
        let mut bytes = disk::first_sector(8, -10, 4);
        let end = clusters.iter().map(|(at, b)| at * CLUSTER + b.len()).max();
        bytes.resize(end.unwrap(), 0);
        for (at, content) in clusters {
            bytes[at * CLUSTER..][..content.len()].copy_from_slice(content);
        }
        Cursor::new(bytes)
    }

    fn file(name: &str) -> Vec<u8> {
        disk::record(false, &[Attribute::Name(5, 1, name)])
    }

    fn names(drive: &mut Cursor<Vec<u8>>) -> io::Result<Vec<(u32, String)>> {
        let mut found = vec![];
        read(drive, |number, record| {
            found.extend(record.names.into_iter().map(|n| (number, n.text)));
        })?;
        Ok(found)
    }

    #[test]
    fn reads_a_table_in_several_pieces() {
        let size = 12 * 1024;
        let table = disk::record(
            false,
            &[
                Attribute::Name(5, 3, "$MFT"),
                Attribute::Contents(0, size, &[(1, 4), (2, 9)]),
            ],
        );
        let empty = vec![0; 1024];
        let mut drive = drive(&[
            (
                4,
                [table, file("one"), empty.clone(), file("three")].concat(),
            ),
            (
                9,
                [file("four"), empty.clone(), empty.clone(), empty].concat(),
            ),
            (
                10,
                [file("eight"), file("nine"), file("ten"), file("eleven")].concat(),
            ),
        ]);
        let expected = [
            (0, "$MFT"),
            (1, "one"),
            (3, "three"),
            (4, "four"),
            (8, "eight"),
            (9, "nine"),
            (10, "ten"),
            (11, "eleven"),
        ];
        assert_eq!(
            names(&mut drive).unwrap(),
            expected.map(|(n, s)| (n, s.to_string()))
        );
    }

    /// Clusters are given out whole, so there can be old records behind the end.
    #[test]
    fn stops_at_the_end_of_the_table() {
        let table = disk::record(false, &[Attribute::Contents(0, 2048, &[(1, 4)])]);
        let mut drive = drive(&[(4, [table, file("in"), file("old"), file("old")].concat())]);
        assert_eq!(names(&mut drive).unwrap(), [(1, "in".to_string())]);
    }

    /// The table of a full drive can be in so many pieces that the list of them needs more records.
    #[test]
    fn finds_the_pieces_that_are_listed_elsewhere() {
        let table = disk::record(false, &[Attribute::Contents(0, 12 * 1024, &[(1, 4)])]);
        let mut more = disk::record(false, &[Attribute::Contents(1, 0, &[(1, 20)])]);
        disk::belongs_to(&mut more, 0);
        let mut last = disk::record(false, &[Attribute::Contents(2, 0, &[(1, 7)])]);
        disk::belongs_to(&mut last, 0);
        let rest = |a: &str| [file(a), file("x"), file("x"), file("x")].concat();
        let mut drive = drive(&[
            (4, [table, file("one"), more, file("x")].concat()),
            (20, [file("four"), last, file("x"), file("x")].concat()),
            (7, rest("eight")),
        ]);
        let found = names(&mut drive).unwrap();
        for (number, name) in [(1, "one"), (4, "four"), (8, "eight")] {
            assert!(found.contains(&(number, name.to_string())), "{found:?}");
        }
        assert_eq!(found.len(), 9);
    }

    /// Finding half of the files would be worse than an error.
    #[test]
    fn a_table_with_a_missing_piece_is_an_error() {
        let table = disk::record(false, &[Attribute::Contents(0, 12 * 1024, &[(1, 4)])]);
        let mut drive = drive(&[(4, [table, file("one")].concat()), (5, vec![0; CLUSTER])]);
        let error = names(&mut drive).unwrap_err().to_string();
        assert!(error.contains("12288"), "{error}");
    }

    #[test]
    fn other_drives_are_an_error() {
        assert!(names(&mut Cursor::new(vec![0; 100_000])).is_err());
        assert!(names(&mut Cursor::new(vec![])).is_err());
        // NTFS, but the table is not where it should be.
        assert!(names(&mut drive(&[(9, file("x"))])).is_err());
    }
}
