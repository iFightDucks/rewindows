//! File search in two parts: a service that reads the drive and answers questions, which takes full
//! rights, and a small program that takes them from launchers, which has to happen in the user's own
//! session. `rewindows install search` puts the service in place, and the service starts the rest.

mod service;

use std::{
    env, io,
    process::ExitCode,
    sync::{Arc, PoisonError, RwLock, mpsc},
    thread,
    time::{Duration, Instant},
};

use rw_search::{
    drive::{self, Drive},
    messages, pipe,
    quiet::Quiet,
    window,
};

const PIPE: &str = r"\\.\pipe\rewindows-search";
const BETWEEN_TRIES: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let result = match arguments[..] {
        ["run", _] => service::run(),
        ["serve", drive, account] => serve(drive, account),
        ["window"] => loop {
            if let Err(e) = window::answer_launchers(window::EVERYTHING, PIPE) {
                eprintln!("{e}");
            }
            thread::sleep(BETWEEN_TRIES);
        },
        _ => {
            eprintln!(
                "To put file search in place: rewindows install search\n\n\
                 To try it by hand:\n  \
                 rw-search serve <drive, such as C:> <account that may ask>\n  \
                 rw-search window"
            );
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// The service without Windows' service manager.
fn serve(drive: &str, account: &str) -> io::Result<()> {
    let (send, failed) = mpsc::channel();
    let fail = move |e| drop(send.send(e));
    println!(
        "{}",
        begin(
            drive,
            account,
            &Quiet::default(),
            |s| eprintln!("{s}"),
            fail
        )?
    );
    Err(failed.recv().map_err(io::Error::other)?)
}

/// Reads the drive, and says what it found. From then on questions are answered, until `failed` is
/// told what went wrong. No answers are better than old ones, because launchers notice those.
fn begin(
    drive: &str,
    account: &str,
    quiet: &Quiet,
    note: impl Fn(&str) + Send + 'static,
    failed: impl Fn(io::Error) + Clone + Send + 'static,
) -> io::Result<String> {
    let start = Instant::now();
    let drive = Drive::open(drive)?;
    // Noted before reading, so that nothing that happens meanwhile is missed.
    let place = drive.now()?;
    let index = drive.read()?;
    let found = format!(
        "{} names in {} ms, {} MB",
        index.len(),
        start.elapsed().as_millis(),
        index.bytes() >> 20
    );
    let index = Arc::new(RwLock::new(index));
    let (answers, quiet, account) = (index.clone(), quiet.clone(), account.to_string());
    let lost = failed.clone();
    thread::spawn(move || lost(drive::keep_up(&drive, &index, place, note)));
    thread::spawn(move || {
        let result = pipe::serve(PIPE, &account, move |question| {
            quiet.somebody_asked();
            let index = answers.read().unwrap_or_else(PoisonError::into_inner);
            messages::answer(&index, question)
        });
        failed(
            result
                .err()
                .unwrap_or_else(|| io::Error::other("the pipe is gone")),
        );
    });
    Ok(found)
}
