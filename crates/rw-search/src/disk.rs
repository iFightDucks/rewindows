//! Builds pieces of a pretend NTFS drive for the tests.

pub enum Attribute<'a> {
    /// When the contents were last changed.
    Modified(u64),
    /// Folder, kind of name, text.
    Name(u32, u8, &'a str),
    /// The records the names of this file are in, because they didn't fit in its own.
    NamesElsewhere(&'a [u32]),
    /// The same, but even the list of them didn't fit.
    ListElsewhere,
    /// First cluster of the file, size in bytes, and stretches of (length, start).
    Contents(u64, u64, &'a [(u64, u64)]),
}

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    bytes[at..at + value.len()].copy_from_slice(value);
}

/// With 512-byte sectors. Sizes are as they are stored: negative ones are powers of two.
pub fn first_sector(cluster: i8, record: i8, table: u64) -> Vec<u8> {
    let mut sector = vec![0; 512];
    put(&mut sector, 3, b"NTFS    ");
    put(&mut sector, 0x0b, &512u16.to_le_bytes());
    put(&mut sector, 0x0d, &cluster.to_le_bytes());
    put(&mut sector, 0x30, &table.to_le_bytes());
    put(&mut sector, 0x40, &record.to_le_bytes());
    sector
}

fn attribute(what: &Attribute) -> Vec<u8> {
    let resident = |kind: u32, content: &[u8]| {
        let mut bytes = vec![0; 24];
        put(&mut bytes, 0, &kind.to_le_bytes());
        put(&mut bytes, 0x10, &(content.len() as u32).to_le_bytes());
        put(&mut bytes, 0x14, &24u16.to_le_bytes());
        bytes.extend(content);
        bytes
    };
    let mut bytes = match *what {
        Attribute::Modified(time) => {
            let mut content = [0; 48];
            put(&mut content, 8, &time.to_le_bytes());
            resident(0x10, &content)
        }
        Attribute::Name(folder, kind, text) => {
            let text: Vec<u16> = text.encode_utf16().collect();
            let mut content = vec![0; 0x42];
            put(&mut content, 0, &u64::from(folder).to_le_bytes());
            // How often the folder's record was used before. Not part of its number.
            put(&mut content, 6, &7u16.to_le_bytes());
            content[0x40] = text.len() as u8;
            content[0x41] = kind;
            content.extend(text.iter().flat_map(|c| c.to_le_bytes()));
            resident(0x30, &content)
        }
        Attribute::NamesElsewhere(records) => {
            let mut content = vec![];
            // Dates are in the list too, and stay in the file's own record.
            for (kind, record) in [(0x10, 0)]
                .into_iter()
                .chain(records.iter().map(|r| (0x30, *r)))
            {
                let mut entry = [0; 0x20];
                put(&mut entry, 0, &u32::to_le_bytes(kind));
                put(&mut entry, 4, &0x20u16.to_le_bytes());
                put(&mut entry, 0x10, &u64::from(record).to_le_bytes());
                put(&mut entry, 0x16, &3u16.to_le_bytes());
                content.extend(entry);
            }
            resident(0x20, &content)
        }
        Attribute::ListElsewhere => {
            let mut bytes = attribute(&Attribute::Contents(0, 900, &[(1, 9)]));
            put(&mut bytes, 0, &0x20u32.to_le_bytes());
            bytes
        }
        Attribute::Contents(first, size, runs) => {
            let mut bytes = vec![0; 64];
            put(&mut bytes, 0, &0x80u32.to_le_bytes());
            bytes[8] = 1;
            put(&mut bytes, 0x10, &first.to_le_bytes());
            put(&mut bytes, 0x20, &64u16.to_le_bytes());
            put(&mut bytes, 0x30, &size.to_le_bytes());
            let mut before = 0;
            for &(length, start) in runs {
                // Each start is stored as the distance from the one before. Always the full size here.
                bytes.push(0x88);
                bytes.extend(length.to_le_bytes());
                bytes.extend((start as i64 - before).to_le_bytes());
                before = start as i64;
            }
            bytes.push(0);
            bytes
        }
    };
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    let length = bytes.len() as u32;
    put(&mut bytes, 4, &length.to_le_bytes());
    bytes
}

/// A record of 1024 bytes, the way it is on the drive.
pub fn record(is_folder: bool, attributes: &[Attribute]) -> Vec<u8> {
    let mut bytes = vec![0; 0x38];
    put(&mut bytes, 0, b"FILE");
    put(&mut bytes, 4, &0x30u16.to_le_bytes());
    put(&mut bytes, 6, &3u16.to_le_bytes());
    put(&mut bytes, 0x14, &0x38u16.to_le_bytes());
    bytes[0x16] = 1 | u8::from(is_folder) << 1;
    for a in attributes {
        bytes.extend(attribute(a));
    }
    bytes.extend(0xffff_ffffu32.to_le_bytes());
    assert!(bytes.len() <= 1022, "too much for one record");
    bytes.resize(1024, 0);
    let mark = [0xab, 0xcd];
    put(&mut bytes, 0x30, &mark);
    for sector in 0..2 {
        let end = sector * 512 + 510;
        let real = [bytes[end], bytes[end + 1]];
        put(&mut bytes, 0x32 + sector * 2, &real);
        put(&mut bytes, end, &mark);
    }
    bytes
}

/// One entry of the change log: which file, in which folder, and what happened.
pub fn change(number: u32, folder: u32, reason: u32, name: &str) -> Vec<u8> {
    let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut bytes = vec![0; 0x3c];
    put(&mut bytes, 4, &2u16.to_le_bytes());
    put(&mut bytes, 8, &(u64::from(number) | 9 << 48).to_le_bytes());
    put(&mut bytes, 16, &(u64::from(folder) | 4 << 48).to_le_bytes());
    put(&mut bytes, 0x28, &reason.to_le_bytes());
    put(&mut bytes, 0x38, &(name.len() as u16).to_le_bytes());
    put(&mut bytes, 0x3a, &0x3cu16.to_le_bytes());
    bytes.extend(name);
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    let length = bytes.len() as u32;
    put(&mut bytes, 0, &length.to_le_bytes());
    bytes
}

/// Folders and names of one file, the way Windows lists them.
pub fn links(names: &[(u32, &str)]) -> Vec<u8> {
    let mut bytes = vec![0; 8];
    put(&mut bytes, 4, &(names.len() as u32).to_le_bytes());
    for (at, (folder, name)) in names.iter().enumerate() {
        let letters: Vec<u16> = name.encode_utf16().collect();
        let mut entry = vec![0; 20];
        put(&mut entry, 8, &(u64::from(*folder) | 6 << 48).to_le_bytes());
        put(&mut entry, 16, &(letters.len() as u32).to_le_bytes());
        entry.extend(letters.into_iter().flat_map(u16::to_le_bytes));
        if at + 1 < names.len() {
            entry.resize(entry.len().next_multiple_of(8), 0);
            let next = entry.len() as u32;
            put(&mut entry, 0, &next.to_le_bytes());
        }
        bytes.extend(entry);
    }
    bytes
}

pub fn belongs_to(record: &mut [u8], other: u32) {
    put(record, 0x20, &u64::from(other).to_le_bytes());
    put(record, 0x26, &3u16.to_le_bytes());
}
