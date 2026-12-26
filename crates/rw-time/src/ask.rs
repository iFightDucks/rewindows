//! Asking the time servers, all at once.

use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket},
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};

use crate::reply::{Refused, Sample, Stamp, question, read};

/// Four operators, so any one of them can fail and three are left to agree. Google and Meta are
/// not among them: they spread leap seconds over many hours, which can't be mixed with others.
pub const SERVERS: [&str; 4] = [
    "time.cloudflare.com:123",
    "time.windows.com:123",
    "time.nist.gov:123",
    "ntp.netnod.se:123",
];

/// How long all of them get together.
const PATIENCE: Duration = Duration::from_secs(3);
/// How long a server is left alone after it asked for fewer questions.
const QUIET: Duration = Duration::from_secs(3600);
/// How soon a stop is noticed while waiting for answers.
const NOTICE: Duration = Duration::from_millis(50);

pub struct Servers {
    servers: Vec<Server>,
    /// Set this to end the wait for answers.
    pub stop: Arc<AtomicBool>,
}

struct Server {
    address: String,
    /// When it may be asked again. `None` is never.
    from: Option<Duration>,
}

impl Servers {
    pub fn new<S: Into<String>>(addresses: impl IntoIterator<Item = S>) -> Self {
        let server = |address: S| Server {
            address: address.into(),
            from: Some(Duration::ZERO),
        };
        Self {
            servers: addresses.into_iter().map(server).collect(),
            stop: Arc::default(),
        }
    }

    /// Asks every server once, and returns the answers that can be used after at most three seconds.
    /// `now` is time since the service started.
    pub fn ask(&mut self, now: Duration) -> Vec<Sample> {
        let end = Instant::now() + PATIENCE;
        let (send, answers) = mpsc::channel();
        for (i, server) in self.servers.iter().enumerate() {
            if server.from.is_some_and(|from| from <= now) {
                let (send, address) = (send.clone(), server.address.clone());
                // Looking up a name can take longer than we want to wait, so nobody waits for the
                // thread itself.
                thread::spawn(move || send.send((i, ask_one(&address, end))));
            }
        }
        drop(send);
        let mut samples = Vec::new();
        while let Some((i, answer)) = next(&answers, end, &self.stop) {
            match answer {
                Ok(Ok(sample)) => samples.push(sample),
                Ok(Err(Refused::GoAway)) => self.servers[i].from = None,
                Ok(Err(Refused::SlowDown)) => self.servers[i].from = Some(now + QUIET),
                Ok(Err(_)) | Err(_) => {}
            }
        }
        samples
    }
}

/// Waits for the next answer. `None` when all are in, the time is up, or we have to stop.
fn next<T>(answers: &Receiver<T>, end: Instant, stop: &AtomicBool) -> Option<T> {
    while !stop.load(Ordering::Relaxed) {
        let left = end.saturating_duration_since(Instant::now());
        match answers.recv_timeout(left.min(NOTICE)) {
            Ok(answer) => return Some(answer),
            Err(RecvTimeoutError::Timeout) if !left.is_zero() => {}
            Err(_) => return None,
        }
    }
    None
}

fn ask_one(address: &str, end: Instant) -> io::Result<Result<Sample, Refused>> {
    let addresses: Vec<_> = address.to_socket_addrs()?.collect();
    let address = pick(&addresses).ok_or(io::ErrorKind::NotFound)?;
    let any: IpAddr = match address {
        SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let socket = UdpSocket::bind((any, 0))?;
    // From now on Windows only passes on what comes from this address.
    socket.connect(address)?;
    let nonce = random()?;
    let question = question(nonce);
    let (sent, timer) = (Stamp::from(SystemTime::now()), Instant::now());
    socket.send(&question)?;
    let mut buffer = [0; 512];
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        socket.set_read_timeout(Some(left))?;
        let size = socket.recv(&mut buffer)?;
        match read(&buffer[..size], nonce, sent, timer.elapsed()) {
            Err(Refused::NotOurs) => {}
            answer => return Ok(answer),
        }
    }
}

/// A number nobody can guess, so nobody can fake an answer without seeing the question.
fn random() -> io::Result<u64> {
    let mut bytes = [0; 8];
    // SAFETY: the buffer is as long as we say. Without a provider, this flag is needed.
    let status = unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    match status {
        0 => Ok(u64::from_ne_bytes(bytes)),
        _ => Err(io::Error::other("Windows has no random numbers")),
    }
}

/// Most home networks still can't be relied on to carry IPv6.
fn pick(addresses: &[SocketAddr]) -> Option<SocketAddr> {
    let four = addresses.iter().find(|a| a.is_ipv4());
    four.or(addresses.first()).copied()
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    const HOUR: Duration = Duration::from_secs(3600);

    /// A time server on this PC that is an hour ahead.
    struct Pretend {
        address: String,
        questions: Arc<Mutex<Vec<[u8; 48]>>>,
    }

    impl Pretend {
        /// `answers` gets the honest answer, and returns everything to send back.
        fn new(answers: impl Fn([u8; 48]) -> Vec<[u8; 48]> + Send + 'static) -> Self {
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            let address = socket.local_addr().unwrap().to_string();
            let questions = Arc::new(Mutex::new(Vec::new()));
            let seen = questions.clone();
            thread::spawn(move || {
                let mut question = [0; 48];
                while let Ok((48, from)) = socket.recv_from(&mut question) {
                    seen.lock().unwrap().push(question);
                    let time = Stamp::from(SystemTime::now() + HOUR).0.to_be_bytes();
                    let mut answer = [0; 48];
                    (answer[0], answer[1]) = (0b00_100_100, 1);
                    answer[24..32].copy_from_slice(&question[40..]);
                    answer[32..40].copy_from_slice(&time);
                    answer[40..].copy_from_slice(&time);
                    for answer in answers(answer) {
                        socket.send_to(&answer, from).unwrap();
                    }
                }
            });
            Self { address, questions }
        }

        fn honest() -> Self {
            Self::new(|answer| vec![answer])
        }

        /// Turns everyone away with this code.
        fn refusing(code: &'static [u8; 4]) -> Self {
            Self::new(|mut answer| {
                (answer[0], answer[1]) = (0b11_100_100, 0);
                answer[12..16].copy_from_slice(code);
                vec![answer]
            })
        }

        fn asked(&self) -> usize {
            self.questions.lock().unwrap().len()
        }
    }

    fn is_an_hour(sample: &Sample) -> bool {
        (sample.offset - HOUR.as_nanos() as i64).abs() < 100_000_000
    }

    #[test]
    fn asks_every_server() {
        let servers = [Pretend::honest(), Pretend::honest(), Pretend::honest()];
        let samples = Servers::new(servers.each_ref().map(|s| &*s.address)).ask(Duration::ZERO);
        assert_eq!(samples.len(), 3);
        assert!(samples.iter().all(is_an_hour), "{samples:?}");
    }

    #[test]
    fn servers_that_can_not_be_reached_do_not_hold_up_the_others() {
        let (honest, silent) = (Pretend::honest(), Pretend::new(|_| vec![]));
        let missing = "no-such-server.invalid:123";
        let start = Instant::now();
        let mut servers = Servers::new([missing, &silent.address, &honest.address]);
        assert_eq!(servers.ask(Duration::ZERO).len(), 1);
        assert_eq!(silent.asked(), 1);
        assert!(start.elapsed() < PATIENCE + Duration::from_secs(1));
    }

    /// Windows calls it a failure when a service takes more than two seconds to react.
    #[test]
    fn a_stop_ends_the_wait_at_once() {
        let silent = Pretend::new(|_| vec![]);
        let mut servers = Servers::new([&*silent.address]);
        let stop = servers.stop.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            stop.store(true, Ordering::Relaxed);
        });
        let start = Instant::now();
        assert!(servers.ask(Duration::ZERO).is_empty());
        let took = start.elapsed();
        assert!(
            took >= Duration::from_millis(200) && took < Duration::from_secs(1),
            "{took:?}"
        );
    }

    /// Looking up a name can take far longer than that, and its thread can't be stopped.
    #[test]
    fn stops_waiting_when_the_time_is_up() {
        let (_still_looking, answers) = mpsc::channel::<()>();
        let start = Instant::now();
        let end = start + Duration::from_millis(200);
        assert_eq!(next(&answers, end, &AtomicBool::new(false)), None);
        let took = start.elapsed();
        assert!(
            took >= Duration::from_millis(200) && took < Duration::from_secs(1),
            "{took:?}"
        );
    }

    #[test]
    fn waits_for_the_real_answer_behind_a_fake_one() {
        let server = Pretend::new(|answer| {
            let mut fake = answer;
            fake[24] ^= 1;
            vec![fake, answer]
        });
        let samples = Servers::new([&*server.address]).ask(Duration::ZERO);
        assert!(samples.len() == 1 && is_an_hour(&samples[0]), "{samples:?}");
    }

    #[test]
    fn every_question_has_its_own_random_number() {
        let server = Pretend::honest();
        let mut servers = Servers::new([&*server.address]);
        (0..5).for_each(|_| drop(servers.ask(Duration::ZERO)));
        let mut questions = server.questions.lock().unwrap().clone();
        questions.sort();
        questions.dedup();
        assert_eq!(questions.len(), 5);
    }

    #[test]
    fn a_server_that_turned_us_away_is_never_asked_again() {
        let server = Pretend::refusing(b"DENY");
        let mut servers = Servers::new([&*server.address]);
        assert!(servers.ask(Duration::ZERO).is_empty());
        assert!(servers.ask(1000 * HOUR).is_empty());
        assert_eq!(server.asked(), 1);
    }

    #[test]
    fn a_server_that_is_too_busy_gets_an_hour_of_rest() {
        let server = Pretend::refusing(b"RATE");
        let mut servers = Servers::new([&*server.address]);
        let minute = Duration::from_secs(60);
        for (now, asked) in [(minute, 1), (HOUR, 1), (HOUR + minute, 2)] {
            servers.ask(now);
            assert_eq!(server.asked(), asked, "at {now:?}");
        }
    }

    #[test]
    fn prefers_the_older_kind_of_address() {
        let [six, four]: [SocketAddr; 2] =
            ["[2001:db8::1]:123", "192.0.2.1:123"].map(|a| a.parse().unwrap());
        assert_eq!(pick(&[six, four]), Some(four));
        assert_eq!(pick(&[six]), Some(six));
        assert_eq!(pick(&[]), None);
    }
}
