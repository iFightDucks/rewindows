//! Takes the place of Everything's window, which is what launchers look for and send questions to.

use std::{
    cell::RefCell,
    fs::File,
    io::{self, Read},
    ptr,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::{DataExchange::COPYDATASTRUCT, Threading::GetCurrentThreadId},
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW,
        MSG, PostThreadMessageW, RegisterClassW, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
        UnregisterClassW, WM_COPYDATA, WM_QUIT, WNDCLASSW,
    },
};

use crate::{
    messages,
    pipe::{self, wide},
};

/// The name launchers look for.
pub const EVERYTHING: &str = "EVERYTHING_TASKBAR_NOTIFICATION";

/// The kind of question we know, `EVERYTHING_IPC_COPYDATA_QUERY2W`.
const QUESTION: usize = 18;
const BETWEEN_TRIES: Duration = Duration::from_millis(500);
/// A launcher that doesn't take its answer by then has crashed.
const PATIENCE_MS: u32 = 5000;

thread_local! {
    /// Where the window of this thread puts its questions.
    static QUESTIONS: RefCell<Option<Sender<Vec<u8>>>> = const { RefCell::new(None) };
}

/// Opens the window once the service answers, passes on questions, and closes it when the service is
/// gone, so that launchers go back to Windows Search. Returns then.
pub fn answer_launchers(window: &str, pipe: &str) -> io::Result<()> {
    let service = loop {
        match pipe::connect(pipe) {
            Ok(service) => break service,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Err(e),
            Err(_) => thread::sleep(BETWEEN_TRIES),
        }
    };
    // The service never says anything here. It is how we notice that it's gone.
    let mut silence = pipe::connect(pipe)?;

    let name = wide(window);
    // SAFETY: the name ends in a zero.
    if !unsafe { FindWindowW(name.as_ptr(), ptr::null()) }.is_null() {
        let text = "another program already answers launchers";
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, text));
    }
    let (send, questions) = mpsc::channel();
    QUESTIONS.set(Some(send));
    let own = open(&name)?;

    // SAFETY: always fine.
    let this_thread = unsafe { GetCurrentThreadId() };
    // SAFETY: at worst the thread is gone, and then nothing happens.
    let close = move || unsafe { PostThreadMessageW(this_thread, WM_QUIT, 0, 0) };
    let address = own as usize;
    thread::spawn(move || {
        let _ = pass_on(service, questions, address);
        close();
    });
    thread::spawn(move || {
        let _ = silence.read(&mut [0]);
        close();
    });

    let mut message = MSG::default();
    // SAFETY: the message is ours, and the window belongs to this thread and is closed once.
    unsafe {
        while GetMessageW(&mut message, ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&message);
        }
        DestroyWindow(own);
        UnregisterClassW(name.as_ptr(), ptr::null_mut());
    }
    QUESTIONS.set(None);
    Ok(())
}

/// Makes a window nobody sees.
fn open(name: &[u16]) -> io::Result<HWND> {
    let description = WNDCLASSW {
        lpfnWndProc: Some(on_message),
        lpszClassName: name.as_ptr(),
        ..WNDCLASSW::default()
    };
    // SAFETY: the name ends in a zero and outlives both calls, and the function has the right form.
    let window = unsafe {
        RegisterClassW(&description);
        CreateWindowExW(
            0,
            name.as_ptr(),
            name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(window)
}

unsafe extern "system" fn on_message(
    window: HWND,
    message: u32,
    wide: WPARAM,
    long: LPARAM,
) -> LRESULT {
    if message == WM_COPYDATA && long != 0 {
        // SAFETY: Windows copied this from the other program, and keeps it until we return.
        let question = unsafe {
            let data = &*(long as *const COPYDATASTRUCT);
            (data.dwData == QUESTION && !data.lpData.is_null()).then(|| {
                let length = data.cbData as usize;
                std::slice::from_raw_parts(data.lpData.cast::<u8>(), length).to_vec()
            })
        };
        // The launcher waits until we return, so the answer comes later and from another thread.
        let accepted = question
            .filter(|q| messages::is_question(q))
            .and_then(|q| QUESTIONS.with_borrow(|to| to.as_ref()?.send(q).ok()));
        return LRESULT::from(accepted.is_some());
    }
    // SAFETY: passes on what we got.
    unsafe { DefWindowProcW(window, message, wide, long) }
}

/// Until the service is gone, or the window.
fn pass_on(mut service: File, questions: Receiver<Vec<u8>>, own: usize) -> io::Result<()> {
    for question in questions {
        let mut list = pipe::ask(&mut service, &question)?;
        let Some((window, number)) = messages::reply_to(&question) else {
            continue;
        };
        let data = COPYDATASTRUCT {
            dwData: number as usize,
            cbData: list.len() as u32,
            lpData: list.as_mut_ptr().cast(),
        };
        // SAFETY: the list lives until after the call, and Windows copies it for the launcher. If the
        // window is gone by now, nothing happens.
        unsafe {
            SendMessageTimeoutW(
                window as usize as HWND,
                WM_COPYDATA,
                own,
                &raw const data as LPARAM,
                SMTO_ABORTIFHUNG,
                PATIENCE_MS,
                ptr::null_mut(),
            )
        };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{ptr, sync::mpsc, thread, time::Duration};

    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::DataExchange::COPYDATASTRUCT,
        UI::WindowsAndMessaging::*,
    };

    use super::*;
    use crate::{
        messages::{
            answer,
            tests::{index, number, question, text},
        },
        pipe::{
            tests::{accept_two, serve_as_tester, wait_for},
            wide,
        },
    };

    thread_local! {
        static REPLY: std::cell::RefCell<Option<(usize, Vec<u8>)>> = const { std::cell::RefCell::new(None) };
    }

    unsafe extern "system" fn on_message(w: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT {
        if m == WM_COPYDATA {
            // SAFETY: Windows passes a valid struct with this message.
            let bytes = unsafe {
                let data = &*(b as *const COPYDATASTRUCT);
                let bytes =
                    std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize);
                (data.dwData, bytes.to_vec())
            };
            REPLY.set(Some(bytes));
            return 1;
        }
        // SAFETY: passes on what we got.
        unsafe { DefWindowProcW(w, m, a, b) }
    }

    fn find(window: &str) -> Option<HWND> {
        // SAFETY: the name ends in a zero.
        let found = unsafe { FindWindowW(wide(window).as_ptr(), ptr::null()) };
        (!found.is_null()).then_some(found)
    }

    /// Asks the way Vicinae does: from a window nobody sees, waiting for a message with the answer.
    fn ask(window: HWND, kind: usize, mut question: Vec<u8>) -> Option<(usize, Vec<u8>)> {
        let class = wide("rewindows-test-asker");
        // SAFETY: everything passed lives until after its call.
        unsafe {
            let description = WNDCLASSW {
                lpfnWndProc: Some(on_message),
                lpszClassName: class.as_ptr(),
                ..Default::default()
            };
            RegisterClassW(&description);
            let own = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            );
            assert!(!own.is_null());
            question[..4].copy_from_slice(&(own as usize as u32).to_le_bytes());
            let data = COPYDATASTRUCT {
                dwData: kind,
                cbData: question.len() as u32,
                lpData: question.as_mut_ptr().cast(),
            };
            REPLY.set(None);
            let accepted =
                SendMessageW(window, WM_COPYDATA, own as usize, &raw const data as isize);
            let reply = (accepted != 0).then(|| {
                wait_for(|| {
                    let mut message = MSG::default();
                    while PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        DispatchMessageW(&message);
                    }
                    REPLY.take()
                })
            });
            DestroyWindow(own);
            reply
        }
    }

    #[test]
    fn a_launcher_gets_its_answer() {
        let (window, pipe) = ("rewindows-test-answer", r"\\.\pipe\rewindows-test-answer");
        thread::spawn(|| answer_launchers(window, pipe));
        thread::sleep(Duration::from_millis(100));
        assert_eq!(
            find(window),
            None,
            "there is no window before the service is ready"
        );
        thread::spawn(move || serve_as_tester(pipe, |question| answer(&index(), question)));
        let found = wait_for(|| find(window));
        for _ in 0..3 {
            let (kind, list) = ask(found, 18, question("1.txt", [0, 0, 50, 4, 14])).unwrap();
            assert_eq!(kind, 0x5678);
            assert_eq!(
                text(&list, number(&list, 24) as usize).0,
                r"C:\Docs\Übung 1.txt"
            );
        }
        // Questions of a kind we don't know are refused at once instead of never answered.
        assert_eq!(ask(found, 2, question("1.txt", [0; 5])), None);
        assert_eq!(ask(found, 18, vec![0; 9]), None);
    }

    /// Launchers set to "automatic" use Windows Search when there is no window.
    #[test]
    fn the_window_goes_away_with_the_service() {
        let (window, pipe) = ("rewindows-test-gone", r"\\.\pipe\rewindows-test-gone");
        let (hang_up, wait) = mpsc::channel::<()>();
        let wait = std::sync::Arc::new(std::sync::Mutex::new(wait));
        // A service that hangs up on everybody, as if it had crashed, once it is asked anything.
        thread::spawn(move || {
            serve_as_tester(pipe, move |_| {
                let _ = wait.lock().unwrap().recv();
                None
            })
        });
        let (done, ended) = mpsc::channel();
        thread::spawn(move || done.send(answer_launchers(window, pipe).is_ok()));
        let found = wait_for(|| find(window));
        drop(hang_up);
        thread::spawn(move || {
            // Never answered. Only the window matters.
            let found = find(window).unwrap();
            // SAFETY: a question without a window to answer to.
            unsafe {
                let mut bytes = question("a", [0, 0, 50, 4, 14]);
                bytes[..4].fill(0);
                let data = COPYDATASTRUCT {
                    dwData: 18,
                    cbData: bytes.len() as u32,
                    lpData: bytes.as_mut_ptr().cast(),
                };
                SendMessageW(found, WM_COPYDATA, 0, &raw const data as isize);
            }
        });
        assert_eq!(ended.recv_timeout(Duration::from_secs(5)), Ok(true));
        assert_eq!(find(window), None);
        let _ = found;
    }

    /// Also when nobody is searching at that moment.
    #[test]
    fn the_window_goes_away_without_a_question() {
        let (window, pipe) = ("rewindows-test-idle", r"\\.\pipe\rewindows-test-idle");
        let service = thread::spawn(|| accept_two(pipe));
        let (done, ended) = mpsc::channel();
        thread::spawn(move || done.send(answer_launchers(window, pipe).is_ok()));
        let links = service.join().unwrap();
        wait_for(|| find(window));
        drop(links);
        assert_eq!(ended.recv_timeout(Duration::from_secs(5)), Ok(true));
        assert_eq!(find(window), None);
    }

    /// The real Everything may be running. Then launchers should keep using that.
    #[test]
    fn stays_away_when_there_is_one_already() {
        let (window, pipe) = ("rewindows-test-two", r"\\.\pipe\rewindows-test-two");
        thread::spawn(move || serve_as_tester(pipe, |question| answer(&index(), question)));
        thread::spawn(|| answer_launchers(window, pipe));
        wait_for(|| find(window));
        let error = answer_launchers(window, pipe).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    }
}
