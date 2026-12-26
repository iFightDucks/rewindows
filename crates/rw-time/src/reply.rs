//! One question to a time server, and what its answer says about our clock.
//!
//! Answers come from the network, so nothing in them is trusted: a bad one is refused, never guessed at.

use std::time::{Duration, SystemTime};

/// The most a single answer may be off by. A slow or vague one says too little to act on.
pub const WORST_MARGIN: i64 = 500_000_000;

/// A moment the way time servers write it: seconds since 1900 in the upper half, the fraction
/// in the lower. It starts again at zero in February 2036, so only differences mean anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp(pub u64);

/// Seconds from 1900, where stamps begin, to 1970, where Unix time begins.
const TO_1970: i128 = 2_208_988_800;
const SECOND: i128 = 1_000_000_000;

impl Stamp {
    /// Nanoseconds from `earlier` to this stamp. Right as long as they are less than 68 years apart.
    fn since(self, earlier: Self) -> i64 {
        let difference = self.0.wrapping_sub(earlier.0) as i64;
        ((i128::from(difference) * SECOND) >> 32) as i64
    }
}

impl From<SystemTime> for Stamp {
    fn from(time: SystemTime) -> Self {
        let since_1970 = match time.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(after) => after.as_nanos() as i128,
            Err(before) => -(before.duration().as_nanos() as i128),
        };
        // Dropping the top bits is what makes it start again in 2036.
        Self((((since_1970 + TO_1970 * SECOND) << 32) / SECOND) as u64)
    }
}

/// What one server says about our clock, in nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    /// What to add to our clock to make it right. Negative if it is ahead.
    pub offset: i64,
    /// The truth is at most this far from `offset`, if the server is right.
    pub margin: i64,
}

/// Why an answer was not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Not an answer to our question. It may be a fake, so keep waiting for the real one.
    NotOurs,
    /// The server asks us to ask less often.
    SlowDown,
    /// The server doesn't want to be asked again.
    GoAway,
    /// The server says it doesn't know the time itself.
    NotSure,
    /// The times in the answer can't all be true.
    Impossible,
    /// The margin is wider than `WORST_MARGIN`.
    TooVague,
}

const VERSION: u8 = 4;
const CLIENT: u8 = 3;
const SERVER: u8 = 4;
/// The two top bits of an answer, when the server's own clock isn't set.
const NOT_SET: u8 = 3;

/// The question. The random number comes back in the answer and proves it is meant for us.
/// It takes the place of our own time, which is nobody's business.
pub fn question(nonce: u64) -> [u8; 48] {
    let mut question = [0; 48];
    question[0] = VERSION << 3 | CLIENT;
    question[40..].copy_from_slice(&nonce.to_be_bytes());
    question
}

/// Reads the answer to the question with this `nonce`, asked at `sent` by our clock.
/// `round_trip` has to come from a timer, because our clock may be changed while we wait.
pub fn read(
    answer: &[u8],
    nonce: u64,
    sent: Stamp,
    round_trip: Duration,
) -> Result<Sample, Refused> {
    // Longer answers have extras at the end that we don't use.
    let answer: &[u8; 48] = answer.first_chunk().ok_or(Refused::NotOurs)?;
    let word = |at: usize| u32::from_be_bytes([0, 1, 2, 3].map(|i| answer[at + i]));
    let stamp = |at: usize| Stamp(u64::from(word(at)) << 32 | u64::from(word(at + 4)));

    let (warning, version, mode) = (answer[0] >> 6, answer[0] >> 3 & 7, answer[0] & 7);
    // Some large servers still answer with version 3. The two are the same for our purposes.
    let known = version == VERSION || version == VERSION - 1;
    if mode != SERVER || !known || stamp(24).0 != nonce {
        return Err(Refused::NotOurs);
    }
    let stratum = answer[1];
    match (stratum, &answer[12..16]) {
        (0, b"RATE") => return Err(Refused::SlowDown),
        (0, b"DENY" | b"RSTR") => return Err(Refused::GoAway),
        (1..16, _) if warning != NOT_SET => {}
        _ => return Err(Refused::NotSure),
    }

    let (received, answered) = (stamp(32), stamp(40));
    let round_trip = i64::try_from(round_trip.as_nanos()).map_err(|_| Refused::TooVague)?;
    let held = answered.since(received);
    if received.0 == 0 || answered.0 == 0 || held < 0 || held > round_trip {
        return Err(Refused::Impossible);
    }
    // We can't know how the travelling time was split between there and back, so half of it is
    // doubt. The same goes for the server's own source, plus whatever its clock has drifted since.
    let nanoseconds = |at: usize| (i64::from(word(at)) * SECOND as i64) >> 16;
    let margin = (round_trip - held) / 2 + nanoseconds(4) / 2 + nanoseconds(8);
    if margin > WORST_MARGIN {
        return Err(Refused::TooVague);
    }
    let offset = (received.since(sent) + answered.since(sent) - round_trip) / 2;
    Ok(Sample { offset, margin })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorded::{RECORDED, Recorded};

    const SECOND: i64 = 1_000_000_000;

    fn read_recorded(r: &Recorded, answer: &[u8]) -> Result<Sample, Refused> {
        let round_trip = Duration::from_nanos(r.round_trip);
        read(answer, r.nonce, Stamp(r.sent), round_trip)
    }

    /// A recorded answer with some bytes replaced.
    fn changed(at: usize, bytes: &[u8]) -> Result<Sample, Refused> {
        let mut answer = RECORDED[0].bytes();
        answer[at..at + bytes.len()].copy_from_slice(bytes);
        read_recorded(&RECORDED[0], &answer)
    }

    /// An answer made by hand: received and sent back by the server at these stamps, 20 ms round trip.
    fn made(sent: u64, received: u64, answered: u64) -> Result<Sample, Refused> {
        let mut answer = [0; 48];
        answer[0] = 0x24;
        answer[1] = 1;
        answer[24..32].copy_from_slice(&7u64.to_be_bytes());
        answer[32..40].copy_from_slice(&received.to_be_bytes());
        answer[40..48].copy_from_slice(&answered.to_be_bytes());
        read(&answer, 7, Stamp(sent), Duration::from_millis(20))
    }

    #[test]
    fn the_question_holds_the_random_number_and_nothing_about_us() {
        let mut expected = [0; 48];
        expected[0] = 0b00_100_011; // no warning, version 4, from a client
        expected[40..48].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(question(0x0102_0304_0506_0708), expected);
    }

    #[test]
    fn reads_real_answers() {
        for r in &RECORDED {
            let sample = read_recorded(r, &r.bytes()).unwrap();
            // A few nanoseconds of rounding is fine.
            assert!((sample.offset - r.offset).abs() < 10, "{}", r.server);
            assert!((sample.margin - r.margin).abs() < 10, "{}", r.server);
        }
    }

    #[test]
    fn a_cut_off_answer_is_refused() {
        let answer = RECORDED[0].bytes();
        for length in 0..48 {
            let result = read_recorded(&RECORDED[0], &answer[..length]);
            assert_eq!(result, Err(Refused::NotOurs), "{length} bytes");
        }
    }

    #[test]
    fn an_answer_to_another_question_is_refused() {
        let r = &RECORDED[0];
        let round_trip = Duration::from_nanos(r.round_trip);
        let result = read(&r.bytes(), r.nonce ^ 1, Stamp(r.sent), round_trip);
        assert_eq!(result, Err(Refused::NotOurs));
    }

    #[test]
    fn only_a_server_can_answer() {
        assert_eq!(changed(0, &[0b00_100_011]), Err(Refused::NotOurs)); // a client's question
        assert_eq!(changed(0, &[0b00_111_100]), Err(Refused::NotOurs)); // a version we don't know
    }

    #[test]
    fn a_server_that_is_not_sure_is_refused() {
        assert_eq!(changed(0, &[0b11_100_100]), Err(Refused::NotSure)); // its clock isn't set
        assert_eq!(changed(1, &[16]), Err(Refused::NotSure)); // no source to set it from
    }

    #[test]
    fn a_server_that_turns_us_away_is_understood() {
        let turned_away = |code: &[u8; 4]| {
            let mut answer = RECORDED[0].bytes();
            answer[0] = 0b11_100_100;
            answer[1] = 0;
            answer[12..16].copy_from_slice(code);
            read_recorded(&RECORDED[0], &answer)
        };
        assert_eq!(turned_away(b"RATE"), Err(Refused::SlowDown));
        assert_eq!(turned_away(b"DENY"), Err(Refused::GoAway));
        assert_eq!(turned_away(b"RSTR"), Err(Refused::GoAway));
        assert_eq!(turned_away(b"INIT"), Err(Refused::NotSure));
    }

    #[test]
    fn times_that_contradict_each_other_are_refused() {
        assert_eq!(changed(32, &[0; 8]), Err(Refused::Impossible)); // no time received
        assert_eq!(changed(40, &[0; 8]), Err(Refused::Impossible)); // no time sent
        // Neither. It would otherwise look like a clock that is years off.
        assert_eq!(made(9 << 32, 0, 0), Err(Refused::Impossible));
        // Sent back a second before it arrived.
        assert_eq!(made(9 << 32, 9 << 32, 8 << 32), Err(Refused::Impossible));
        // Held for a second, although the whole trip took 20 ms.
        assert_eq!(made(9 << 32, 9 << 32, 10 << 32), Err(Refused::Impossible));
    }

    #[test]
    fn a_late_answer_is_too_vague() {
        let r = &RECORDED[0];
        let result = read(&r.bytes(), r.nonce, Stamp(r.sent), Duration::from_secs(3));
        assert_eq!(result, Err(Refused::TooVague));
    }

    #[test]
    fn a_server_that_admits_to_being_far_off_is_too_vague() {
        // Root dispersion of one second.
        assert_eq!(changed(8, &[0, 1, 0, 0]), Err(Refused::TooVague));
    }

    /// Our clock says one second before February 2036's restart, the server says one second after.
    #[test]
    fn the_restart_in_2036_is_not_a_jump() {
        let (before, after) = (0xffff_ffff_0000_0000, 0x0000_0001_0000_0000);
        let sample = made(before, after, after).unwrap();
        assert_eq!(sample.offset, 2 * SECOND - 10_000_000);
        assert_eq!(sample.margin, 10_000_000);
    }

    #[test]
    fn a_clock_that_is_years_off_is_measured_in_full() {
        // 1 January 2000 on our clock, 1 January 2026 on the server: 9497 days.
        let (ours, server) = (3_155_673_600u64 << 32, 3_976_214_400u64 << 32);
        let sample = made(ours, server, server).unwrap();
        assert_eq!(sample.offset, 9497 * 86_400 * SECOND - 10_000_000);
    }

    #[test]
    fn system_time_becomes_a_stamp() {
        let at =
            |seconds, nanos| Stamp::from(SystemTime::UNIX_EPOCH + Duration::new(seconds, nanos));
        // The number of seconds between 1900 and 1970, from the RFC.
        assert_eq!(at(0, 0), Stamp(2_208_988_800 << 32));
        assert_eq!(at(1, 500_000_000), Stamp((2_208_988_801 << 32) | 1 << 31));
        // 7 February 2036, 06:28:16: the restart.
        assert_eq!(at(2_085_978_496, 0), Stamp(0));
    }

    #[test]
    fn no_answer_can_make_it_panic() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..200_000 {
            let mut answer = Vec::new();
            (0..6).for_each(|_| answer.extend(random().to_be_bytes()));
            answer[0] = 0x24;
            answer[1] = 1 + answer[1] % 15;
            answer[24..32].copy_from_slice(&7u64.to_be_bytes());
            let round_trip = Duration::from_nanos(random() >> (random() % 64));
            let _ = read(&answer, 7, Stamp(random()), round_trip);
        }
    }
}
