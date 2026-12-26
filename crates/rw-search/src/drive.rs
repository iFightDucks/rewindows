//! The calls to Windows for reading a drive. They take full rights.

use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::io::{AsRawHandle, FromRawHandle},
    ptr,
    sync::{PoisonError, RwLock},
    thread,
    time::Duration,
};

use windows_sys::Wdk::Storage::FileSystem::{FileHardLinkInformation, NtQueryInformationFile};
use windows_sys::Win32::{
    Foundation::{ERROR_HANDLE_EOF, ERROR_INVALID_PARAMETER, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_DESCRIPTOR,
        FILE_ID_DESCRIPTOR_0, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdBothDirectoryInfo, FileIdType,
        GetFileInformationByHandleEx, OpenFileById, SYNCHRONIZE,
    },
    System::{
        IO::{DeviceIoControl, IO_STATUS_BLOCK},
        Ioctl::{
            FSCTL_GET_NTFS_FILE_RECORD, FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL,
            READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0,
        },
    },
};

use crate::{
    changes::{self, Records},
    index::Index,
    ntfs::{self, Name, Record},
};

/// How much of the change log is read at a time.
const PIECE: usize = 1 << 18;
/// Some program is always writing something. Looking it all up twice a second is enough.
const BETWEEN_LOOKS: Duration = Duration::from_millis(500);
/// The number of the record and its length, in front of the record.
const RECORD_HEADER: usize = 12;
const LARGEST_RECORD: usize = 1 << 16;
/// Room for the 1024 names a file can have at most, if all of them are as long as possible.
const ALL_LINKS: usize = 1024 * 544;
/// How much is read at a time of what is in a folder.
const LIST: usize = 1 << 16;

pub struct Drive {
    name: String,
    volume: File,
}

/// A place in the change log.
#[derive(Clone, Copy)]
pub struct Place {
    log: u64,
    next: i64,
}

impl Drive {
    /// Opens a drive such as `C:`.
    pub fn open(name: &str) -> io::Result<Self> {
        Ok(Self {
            name: name.into(),
            volume: File::open(format!(r"\\.\{name}"))?,
        })
    }

    /// The end of the change log.
    pub fn now(&self) -> io::Result<Place> {
        let mut log = [USN_JOURNAL_DATA_V0::default()];
        call(&self.volume, FSCTL_QUERY_USN_JOURNAL, &[(); 0], &mut log)?;
        Ok(Place {
            log: log[0].UsnJournalID,
            next: log[0].NextUsn,
        })
    }

    /// Reads all names.
    pub fn read(&self) -> io::Result<Index> {
        // Otherwise the newest files may only be in memory. This takes the right to write.
        let volume = format!(r"\\.\{}", self.name);
        OpenOptions::new().write(true).open(volume)?.sync_all()?;
        Index::read(&self.name, &mut &self.volume)
    }

    /// Keeps the index up to date, from a place noted before it was read. Only returns if that is no
    /// longer possible, for example because the log was deleted. Then everything has to be read again.
    pub fn follow(&self, index: &RwLock<Index>, mut place: Place) -> io::Error {
        loop {
            match self.follow_once(index, &mut place) {
                // There is more already.
                Ok(length) if length > PIECE / 2 => {}
                Ok(_) => thread::sleep(BETWEEN_LOOKS),
                Err(e) => return e,
            }
        }
    }

    fn follow_once(&self, index: &RwLock<Index>, place: &mut Place) -> io::Result<usize> {
        let question = [READ_USN_JOURNAL_DATA_V0 {
            StartUsn: place.next,
            ReasonMask: u32::MAX,
            ReturnOnlyOnClose: 0,
            Timeout: 0,
            // Waits until there is something.
            BytesToWaitFor: 1,
            UsnJournalID: place.log,
        }];
        let mut log = vec![0u8; PIECE];
        let length = call(&self.volume, FSCTL_READ_USN_JOURNAL, &question, &mut log)?;
        // It starts with the place to go on from.
        let (next, log) = log[..length]
            .split_first_chunk()
            .ok_or(io::ErrorKind::InvalidData)?;
        place.next = i64::from_le_bytes(*next);
        changes::apply(index, self, &changes::changed(log))?;
        Ok(length)
    }
}

impl Records for Drive {
    fn record(&self, number: u32) -> io::Result<Option<Record>> {
        let Some(mut answer) = self.raw_record(number)? else {
            return Ok(None);
        };
        let id = id(number, &answer);
        let mut record = ntfs::record_from_windows(&mut answer);
        if let Some(record) = record.as_mut().filter(|r| r.names_unknown) {
            // If this doesn't work, the names stay as they were.
            if let Some(names) = self.all_names(id) {
                record.names = names;
                record.names_in.clear();
                record.names_unknown = false;
            }
        }
        Ok(record)
    }

    fn inside(&self, folder: u32) -> io::Result<Vec<u32>> {
        let mut numbers = vec![];
        let Some(record) = self.raw_record(folder)? else {
            return Ok(numbers);
        };
        // It may be gone already, or closed even to the system. Then there is nothing to find.
        let Some(folder) = self.open_by_id(id(folder, &record), FILE_LIST_DIRECTORY | SYNCHRONIZE)
        else {
            return Ok(numbers);
        };
        // Numbers of eight bytes, because Windows wants the answer to start at such a place.
        let mut answer = vec![0u64; LIST / 8];
        // SAFETY: the size is that of the answer in bytes.
        while unsafe {
            GetFileInformationByHandleEx(
                folder.as_raw_handle(),
                FileIdBothDirectoryInfo,
                answer.as_mut_ptr().cast(),
                LIST as u32,
            )
        } != 0
        {
            let bytes: Vec<u8> = answer.iter().flat_map(|n| n.to_le_bytes()).collect();
            numbers.extend(ntfs::children(&bytes).ok_or(io::ErrorKind::InvalidData)?);
        }
        Ok(numbers)
    }
}

/// How Windows calls a file: its number, and how often that was used before. Without the right count,
/// Windows takes the number for that of an older file.
fn id(number: u32, record: &[u8]) -> i64 {
    let uses = ntfs::u16_at(record, 0x10).unwrap_or(0);
    i64::from(number) | i64::from(uses) << 48
}

impl Drive {
    /// A record as it is on the drive, or nothing if the number isn't used.
    fn raw_record(&self, number: u32) -> io::Result<Option<Vec<u8>>> {
        let mut answer = vec![0u8; RECORD_HEADER + LARGEST_RECORD];
        let question = [i64::from(number)];
        let length = match call(
            &self.volume,
            FSCTL_GET_NTFS_FILE_RECORD,
            &question,
            &mut answer,
        ) {
            Ok(length) => length,
            // A number behind the end of the table
            Err(e)
                if [ERROR_INVALID_PARAMETER, ERROR_HANDLE_EOF]
                    .map(|e| Some(e as i32))
                    .contains(&e.raw_os_error()) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        // If the number isn't used, Windows returns the next lower one that is.
        if ntfs::number(&answer, 0) != Some(number) {
            return Ok(None);
        }
        let size = ntfs::u32_at(&answer, 8).unwrap_or(0) as usize;
        let end = (RECORD_HEADER + size).min(length);
        answer.truncate(end);
        Ok(Some(answer.split_off(RECORD_HEADER)))
    }

    fn open_by_id(&self, id: i64, rights: u32) -> Option<File> {
        let description = FILE_ID_DESCRIPTOR {
            dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
            Type: FileIdType,
            Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: id },
        };
        // SAFETY: the drive is open, and the description lives until after the call.
        let handle = unsafe {
            OpenFileById(
                self.volume.as_raw_handle(),
                &description,
                rights,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null(),
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        // SAFETY: the handle is ours alone, and is closed together with the file.
        Some(unsafe { File::from_raw_handle(handle) })
    }

    /// Asks Windows for the names of a file. Slower than reading its record, but there can be so many
    /// that the record doesn't even say where they are.
    fn all_names(&self, id: i64) -> Option<Vec<Name>> {
        let file = self.open_by_id(id, FILE_READ_ATTRIBUTES)?;
        let mut answer = vec![0u8; ALL_LINKS];
        let mut status = IO_STATUS_BLOCK::default();
        // SAFETY: the size is that of the answer in bytes.
        let result = unsafe {
            NtQueryInformationFile(
                file.as_raw_handle(),
                &mut status,
                answer.as_mut_ptr().cast(),
                ALL_LINKS as u32,
                FileHardLinkInformation,
            )
        };
        // Anything but 0 means that not all of them fit, or none.
        (result == 0).then(|| ntfs::links(&answer))?
    }
}

/// Asks the drive something, and returns how many bytes the answer has.
fn call<Q: Copy, A: Copy>(
    volume: &File,
    what: u32,
    question: &[Q],
    answer: &mut [A],
) -> io::Result<usize> {
    let mut length = 0;
    // SAFETY: both are plain numbers, and the sizes are theirs in bytes.
    let worked = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(),
            what,
            question.as_ptr().cast(),
            size_of_val(question) as u32,
            answer.as_mut_ptr().cast(),
            size_of_val(answer) as u32,
            &mut length,
            ptr::null_mut(),
        )
    };
    match worked {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(length as usize),
    }
}

/// Follows the drive for good, and reads everything again if it loses track. Only returns if even
/// that fails.
pub fn keep_up(
    drive: &Drive,
    index: &RwLock<Index>,
    mut place: Place,
    note: impl Fn(&str),
) -> io::Error {
    loop {
        let e = drive.follow(index, place);
        note(&format!(
            "Lost track of {}, so it is read again: {e}",
            drive.name
        ));
        // In case this happens every time
        thread::sleep(Duration::from_secs(10));
        let again = drive.now().and_then(|now| Ok((now, drive.read()?)));
        match again {
            Ok((now, fresh)) => {
                place = now;
                *index.write().unwrap_or_else(PoisonError::into_inner) = fresh;
            }
            Err(e) => return e,
        }
    }
}
