//! How the part that answers launchers talks to the service that knows the files.

use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{fs::OpenOptionsExt, io::FromRawHandle},
    ptr, thread,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_PIPE_BUSY, HANDLE, INVALID_HANDLE_VALUE, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_GENERIC_READ, FILE_WRITE_DATA, PIPE_ACCESS_DUPLEX,
        SECURITY_IDENTIFICATION,
    },
    System::{
        Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS},
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

/// Longer questions are refused.
const LONGEST: usize = 1 << 16;
const LONGEST_BUSY: Duration = Duration::from_secs(2);
/// Every connection takes a thread, so there is a limit.
const MOST_CONNECTIONS: u32 = 16;
/// Reading and writing, but not adding another end to the pipe, which would be answering for us.
const ASKING: u32 = FILE_GENERIC_READ | FILE_WRITE_DATA;

/// Answers questions until the program ends. Only the system and the given account can ask.
/// `answer` gets a question and returns nothing if it isn't one.
pub fn serve(
    name: &str,
    account: &str,
    answer: impl Fn(&[u8]) -> Option<Vec<u8>> + Clone + Send + 'static,
) -> io::Result<()> {
    let rules = format!("D:P(A;;GA;;;SY)(A;;{ASKING:#x};;;{account})");
    serve_by(&rules, name, answer)
}

fn serve_by(
    rules: &str,
    name: &str,
    answer: impl Fn(&[u8]) -> Option<Vec<u8>> + Clone + Send + 'static,
) -> io::Result<()> {
    let rules = Rules::new(rules)?;
    let mut first = FILE_FLAG_FIRST_PIPE_INSTANCE;
    loop {
        let link = match wait_for_somebody(name, &rules, first) {
            Ok(link) => link,
            Err(e) if first == 0 && e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(e) => return Err(e),
        };
        first = 0;
        let answer = answer.clone();
        thread::spawn(move || talk(link, answer));
    }
}

/// Until the other side hangs up, or says something that isn't a question.
fn talk(mut link: File, answer: impl Fn(&[u8]) -> Option<Vec<u8>>) -> Option<()> {
    loop {
        let question = read(&mut link, LONGEST).ok()?;
        write(&mut link, &answer(&question)?).ok()?;
    }
}

fn wait_for_somebody(name: &str, rules: &Rules, first: u32) -> io::Result<File> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: rules.0,
        bInheritHandle: 0,
    };
    // SAFETY: the name ends in a zero, and the rules live until after the call.
    let handle = unsafe {
        CreateNamedPipeW(
            wide(name).as_ptr(),
            PIPE_ACCESS_DUPLEX | first,
            PIPE_REJECT_REMOTE_CLIENTS,
            MOST_CONNECTIONS,
            1 << 16,
            1 << 16,
            0,
            &attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is ours alone, and is closed together with the file.
    let link = unsafe { File::from_raw_handle(handle) };
    // An error only means that somebody was there before we started waiting, or even left again. That
    // is noticed when talking to them.
    // SAFETY: the handle is open.
    unsafe { ConnectNamedPipe(handle, ptr::null_mut()) };
    Ok(link)
}

/// Connects to the service, if it is ready.
pub fn connect(name: &str) -> io::Result<File> {
    let start = Instant::now();
    loop {
        let link = OpenOptions::new()
            .access_mode(ASKING)
            // Whoever is at the other end can't act in our name.
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(name);
        match link {
            // Somebody else has just connected, and the service isn't ready for the next one yet.
            Err(e)
                if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                    && start.elapsed() < LONGEST_BUSY =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            link => return link,
        }
    }
}

pub fn ask(service: &mut File, question: &[u8]) -> io::Result<Vec<u8>> {
    write(service, question)?;
    read(service, u32::MAX as usize)
}

/// Everything said through the pipe starts with its length.
fn write(link: &mut File, bytes: &[u8]) -> io::Result<()> {
    let length: u32 = bytes.len().try_into().map_err(io::Error::other)?;
    link.write_all(&length.to_le_bytes())?;
    link.write_all(bytes)
}

fn read(link: &mut File, longest: usize) -> io::Result<Vec<u8>> {
    let mut length = [0; 4];
    link.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > longest {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; length];
    link.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Who may do what, in the form Windows wants.
struct Rules(*mut core::ffi::c_void);

impl Rules {
    fn new(text: &str) -> io::Result<Self> {
        let mut rules = ptr::null_mut();
        // SAFETY: the text ends in a zero. Windows makes the rules, and we free them once.
        check(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(text).as_ptr(),
                SDDL_REVISION_1,
                &mut rules,
                ptr::null_mut(),
            )
        })?;
        Ok(Self(rules))
    }
}

impl Drop for Rules {
    fn drop(&mut self) {
        // SAFETY: Windows made it with LocalAlloc, and nobody else frees it.
        unsafe { LocalFree(self.0) };
    }
}

/// The account this program runs as, in the form `S-1-5-…`.
pub fn own_account() -> io::Result<String> {
    let mut token = ptr::null_mut();
    // SAFETY: the token is closed once, after its last use.
    unsafe {
        check(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY,
            &mut token,
        ))?;
        let account = account_of(token);
        CloseHandle(token);
        account
    }
}

/// The account a token belongs to.
pub(crate) fn account_of(token: HANDLE) -> io::Result<String> {
    // Numbers of eight bytes, because what Windows writes starts with a pointer.
    let mut user = [0u64; 32];
    let mut text = ptr::null_mut();
    let mut used = 0;
    // SAFETY: the buffer is large enough for any account and aligned for a pointer. The text ends in a
    // zero and is freed once. A token that isn't one only gives an error.
    unsafe {
        check(GetTokenInformation(
            token,
            TokenUser,
            user.as_mut_ptr().cast(),
            size_of_val(&user) as u32,
            &mut used,
        ))?;
        let user = &*user.as_ptr().cast::<TOKEN_USER>();
        check(ConvertSidToStringSidW(user.User.Sid, &mut text))?;
        let length = (0..).take_while(|i| *text.add(*i) != 0).count();
        let account = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        Ok(account)
    }
}

pub(crate) fn check(result: i32) -> io::Result<()> {
    match result {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Text the way Windows wants it: in UTF-16, with a zero at the end.
pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn wait_for<T>(mut what: impl FnMut() -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            match what() {
                Some(found) => return found,
                None if start.elapsed() > Duration::from_secs(5) => panic!("it didn't happen"),
                None => thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    /// Only the system can add more ends to the real pipe, and the tests don't run as the system.
    pub fn serve_as_tester(
        name: &str,
        answer: impl Fn(&[u8]) -> Option<Vec<u8>> + Clone + Send + 'static,
    ) -> io::Result<()> {
        let rules = format!("D:P(A;;GA;;;{})", own_account()?);
        serve_by(&rules, name, answer)
    }

    /// A service that lets two connect and never says anything.
    pub fn accept_two(name: &str) -> [File; 2] {
        let rules = Rules::new(&format!("D:P(A;;GA;;;{})", own_account().unwrap())).unwrap();
        [(); 2].map(|()| wait_for_somebody(name, &rules, 0).unwrap())
    }

    fn start(name: &'static str) {
        thread::spawn(move || {
            serve_as_tester(name, |question| match question {
                b"nonsense" => None,
                _ => Some([question, b"!"].concat()),
            })
        });
    }

    #[test]
    fn asks_and_answers() {
        let name = r"\\.\pipe\rewindows-test-asks";
        assert!(connect(name).is_err(), "nobody is there yet");
        start(name);
        let mut one = wait_for(|| connect(name).ok());
        let mut two = wait_for(|| connect(name).ok());
        assert_eq!(ask(&mut one, b"hello").unwrap(), b"hello!");
        assert_eq!(ask(&mut two, b"").unwrap(), b"!");
        let long = vec![7; LONGEST];
        assert_eq!(ask(&mut one, &long).unwrap().len(), LONGEST + 1);
    }

    /// After somebody connects, it takes the service a moment until the next one can.
    #[test]
    fn several_can_connect_at_once() {
        let name = r"\\.\pipe\rewindows-test-at-once";
        start(name);
        wait_for(|| connect(name).ok());
        let links: Vec<_> = (0..MOST_CONNECTIONS / 2).map(|_| connect(name)).collect();
        for link in links {
            assert_eq!(ask(&mut link.unwrap(), b"a").unwrap(), b"a!");
        }
    }

    /// Whoever sends nonsense is hung up on. Everybody else goes on.
    #[test]
    fn nonsense_ends_the_connection() {
        let name = r"\\.\pipe\rewindows-test-nonsense";
        start(name);
        let mut good = wait_for(|| connect(name).ok());
        let mut bad = wait_for(|| connect(name).ok());
        assert!(ask(&mut bad, b"nonsense").is_err());
        let mut bad = wait_for(|| connect(name).ok());
        assert!(ask(&mut bad, &vec![0; LONGEST + 1]).is_err());
        assert_eq!(ask(&mut good, b"hello").unwrap(), b"hello!");
    }

    #[test]
    fn connections_are_free_again_after_use() {
        let name = r"\\.\pipe\rewindows-test-many";
        start(name);
        for _ in 0..100 {
            let mut link = wait_for(|| connect(name).ok());
            assert_eq!(ask(&mut link, b"a").unwrap(), b"a!");
        }
    }

    #[test]
    fn other_accounts_are_refused() {
        let name = r"\\.\pipe\rewindows-test-refused";
        let guests = "S-1-5-32-546";
        thread::spawn(move || serve(name, guests, |_| None));
        let error = wait_for(|| match connect(name) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            other => Some(other),
        });
        assert_eq!(error.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    /// Otherwise another program could be the first and answer in our place.
    #[test]
    fn a_taken_name_is_an_error() {
        let name = r"\\.\pipe\rewindows-test-taken";
        start(name);
        wait_for(|| connect(name).ok());
        assert!(serve(name, &own_account().unwrap(), |_| None).is_err());
    }

    /// The account that may ask can't add an end of its own, which would get some of the questions.
    #[test]
    fn those_who_ask_can_not_answer() {
        let name = r"\\.\pipe\rewindows-test-strict";
        let account = own_account().unwrap();
        let server = thread::spawn(move || serve(name, &account, |_| None));
        wait_for(|| connect(name).ok());
        let error = server.join().unwrap().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }
}
