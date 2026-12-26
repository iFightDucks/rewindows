//! Notes in Windows' own event log, under Application, where Event Viewer shows them.

use std::{io, ptr};

use windows_sys::Win32::System::{
    EventLog::{
        DeregisterEventSource, EVENTLOG_INFORMATION_TYPE, EVENTLOG_WARNING_TYPE, REPORT_EVENT_TYPE,
        RegisterEventSourceW, ReportEventW,
    },
    Registry::{HKEY_LOCAL_MACHINE, REG_EXPAND_SZ, RegDeleteTreeW, RegSetKeyValueW},
};

use crate::{Result, windows::wide};

/// The name our notes are filed under.
const SOURCE: &str = "rewindows";
/// A program every Windows has. It holds a message that is nothing but our own text.
const TEXTS: &str = r"%SystemRoot%\System32\EventCreate.exe";

fn key() -> Vec<u16> {
    wide(&format!(
        r"SYSTEM\CurrentControlSet\Services\EventLog\Application\{SOURCE}"
    ))
}

/// Tells Event Viewer how to show our notes. Notes can be written without it, but look broken.
pub fn register() -> Result<()> {
    let texts = wide(TEXTS);
    // SAFETY: all texts end in a zero, and the size is that of the value in bytes.
    let error = unsafe {
        RegSetKeyValueW(
            HKEY_LOCAL_MACHINE,
            key().as_ptr(),
            wide("EventMessageFile").as_ptr(),
            REG_EXPAND_SZ,
            texts.as_ptr().cast(),
            size_of_val(&*texts) as u32,
        )
    };
    done(error)
}

/// Fine if it was never registered.
pub fn unregister() -> Result<()> {
    // SAFETY: the text ends in a zero.
    match unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, key().as_ptr()) } {
        2 => Ok(()), // not found
        error => done(error),
    }
}

fn done(error: u32) -> Result<()> {
    match error {
        0 => Ok(()),
        e => Err(format!("the event log: {}", io::Error::from_raw_os_error(e as i32)).into()),
    }
}

pub fn info(text: &str) {
    write(EVENTLOG_INFORMATION_TYPE, text);
}

pub fn warn(text: &str) {
    write(EVENTLOG_WARNING_TYPE, text);
}

/// A note that can't be written is not worth stopping for.
fn write(kind: REPORT_EVENT_TYPE, text: &str) {
    let text = wide(text);
    // SAFETY: the texts end in a zero, and the handle is closed once.
    unsafe {
        let log = RegisterEventSourceW(ptr::null(), wide(SOURCE).as_ptr());
        if !log.is_null() {
            ReportEventW(
                log,
                kind,
                0,
                1,
                ptr::null_mut(),
                1,
                0,
                &text.as_ptr(),
                ptr::null(),
            );
            DeregisterEventSource(log);
        }
    }
}
