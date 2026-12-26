//! Starts a program in the user's own session, which is where launchers look for the window. The
//! service has a session to itself.

use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    ptr,
};

use windows_sys::Win32::{
    Foundation::{ERROR_PRIVILEGE_NOT_HELD, HANDLE},
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        RemoteDesktop::{
            WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW, WTSEnumerateSessionsW, WTSFreeMemory,
            WTSQueryUserToken,
        },
        Threading::{
            CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessAsUserW, INFINITE,
            PROCESS_INFORMATION, ResumeThread, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
        },
    },
};

use crate::pipe::{account_of, check, wide};

/// Programs that end together with this one, also when it crashes.
pub struct Together(OwnedHandle);

impl Together {
    pub fn new() -> io::Result<Self> {
        // SAFETY: a job without a name, which is ours alone.
        let job = unsafe { owned(CreateJobObjectW(ptr::null(), ptr::null())) }?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the size is that of the limits in bytes.
        check(unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                ptr::from_ref(&limits).cast(),
                size_of_val(&limits) as u32,
            )
        })?;
        Ok(Self(job))
    }

    /// Starts the program where the user of this token is, and with no more rights than they have.
    pub fn start(&self, token: &OwnedHandle, program: &Path, rest: &str) -> io::Result<Process> {
        let mut line = wide(&format!("\"{}\" {rest}", program.display()));
        let mut desktop = wide(r"winsta0\default");
        let how = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: desktop.as_mut_ptr(),
            ..STARTUPINFOW::default()
        };
        let mut started = PROCESS_INFORMATION::default();
        // SAFETY: all texts end in a zero and live until after the call.
        check(unsafe {
            CreateProcessAsUserW(
                token.as_raw_handle(),
                ptr::null(),
                line.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                CREATE_NO_WINDOW | CREATE_SUSPENDED,
                ptr::null(),
                ptr::null(),
                &how,
                &mut started,
            )
        })?;
        // SAFETY: both handles were just given to us. The program only starts running once it is sure
        // to end with us.
        unsafe {
            let process = Process(owned(started.hProcess)?);
            let thread = owned(started.hThread)?;
            let joined = check(AssignProcessToJobObject(
                self.0.as_raw_handle(),
                started.hProcess,
            ));
            if let Err(e) = joined {
                TerminateProcess(started.hProcess, 1);
                return Err(e);
            }
            ResumeThread(thread.as_raw_handle());
            Ok(process)
        }
    }
}

pub struct Process(OwnedHandle);

impl Process {
    /// Returns once the program has ended.
    pub fn wait(&self) {
        // SAFETY: the handle is open.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), INFINITE) };
    }
}

/// What it takes to act for this account, or `None` if it isn't logged in. Only the system may ask.
pub fn logged_in(account: &str) -> io::Result<Option<OwnedHandle>> {
    let mut list: *mut WTS_SESSION_INFOW = ptr::null_mut();
    let mut count = 0;
    // SAFETY: Windows makes the list, and we free it once, after copying the numbers.
    let sessions: Vec<u32> = unsafe {
        check(WTSEnumerateSessionsW(
            WTS_CURRENT_SERVER_HANDLE,
            0,
            1,
            &mut list,
            &mut count,
        ))?;
        let all = std::slice::from_raw_parts(list, count as usize);
        let sessions = all.iter().map(|s| s.SessionId).collect();
        WTSFreeMemory(list.cast());
        sessions
    };
    for session in sessions {
        let mut token = ptr::null_mut();
        // SAFETY: the token is ours if this works.
        let result =
            unsafe { check(WTSQueryUserToken(session, &mut token)).and_then(|()| owned(token)) };
        match result {
            Ok(token) if account_of(token.as_raw_handle())? == account => return Ok(Some(token)),
            Err(e) if e.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD as i32) => return Err(e),
            // Somebody else's, or nobody is logged in there.
            _ => {}
        }
    }
    Ok(None)
}

/// # Safety
/// Nobody else may close the handle.
unsafe fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: promised by the caller.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

#[cfg(test)]
mod tests {
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    use windows_sys::Win32::{
        Security::{TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    use super::*;
    use crate::pipe::own_account;

    const PING: &str = r"C:\Windows\System32\PING.EXE";

    fn own_token() -> OwnedHandle {
        let mut token = ptr::null_mut();
        let rights = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY;
        // SAFETY: the token is ours alone.
        unsafe {
            check(OpenProcessToken(GetCurrentProcess(), rights, &mut token)).unwrap();
            owned(token).unwrap()
        }
    }

    /// Whether the program ended by then.
    fn ends_within(process: Process, time: Duration) -> bool {
        let (send, ended) = mpsc::channel();
        thread::spawn(move || {
            process.wait();
            let _ = send.send(());
        });
        ended.recv_timeout(time).is_ok()
    }

    #[test]
    fn what_was_started_ends_when_we_do() {
        let together = Together::new().unwrap();
        let ping = Path::new(PING);
        let process = together
            .start(&own_token(), ping, "-n 30 127.0.0.1")
            .unwrap();
        let (send, ended) = mpsc::channel();
        thread::spawn(move || {
            process.wait();
            let _ = send.send(());
        });
        assert!(ended.recv_timeout(Duration::from_millis(700)).is_err());
        // Which is what Windows does when a program ends or crashes.
        drop(together);
        assert!(ended.recv_timeout(Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn notices_a_program_that_ends_by_itself() {
        let together = Together::new().unwrap();
        let start = Instant::now();
        let ping = Path::new(PING);
        let process = together
            .start(&own_token(), ping, "-n 1 127.0.0.1")
            .unwrap();
        assert!(ends_within(process, Duration::from_secs(10)));
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_program_that_is_not_there_is_an_error() {
        let together = Together::new().unwrap();
        let nothing = Path::new(r"C:\there is\nothing.exe");
        assert!(together.start(&own_token(), nothing, "").is_err());
    }

    #[test]
    fn knows_whose_a_token_is() {
        let token = own_token();
        let account = account_of(token.as_raw_handle()).unwrap();
        assert_eq!(account, own_account().unwrap());
        assert!(account.starts_with("S-1-5-"));
    }
}
