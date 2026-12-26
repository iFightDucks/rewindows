//! Deciding how to correct the clock, and when to look again.
//!
//! Speeds are in nanoseconds per second: 1,000 of them is one part in a million.
//! `now` is always time since the service started, from a timer that the clock can't disturb.

use std::time::Duration;

use crate::reply::Sample;

/// From here on the clock is set. Below it, only its speed changes, so time never jumps.
pub const LARGE: i64 = 500_000_000;
/// The same for the first answer after starting or waking up. Windows then takes the time from a
/// clock that only counts whole seconds, so it has just jumped anyway and is up to half a second off.
pub const LARGE_AT_FIRST: i64 = 50_000_000;
/// The most the clock's speed is changed: a millisecond each second.
pub const FASTEST: i64 = 1_000_000;

/// What to do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// Set the clock this much further. Negative is back.
    pub set: Option<i64>,
    /// Then let it run this much faster. Negative is slower.
    pub speed: i64,
    /// Then ask the servers again after this long.
    pub wait: Duration,
}

/// The most this PC's own clock can be wrong by itself. Real ones stay well below it.
const WORST_DRIFT: i64 = 500_000;
/// How fast we stop trusting an old answer. A clock we have been correcting is rarely this bad.
const DOUBT: i64 = 50_000;
/// An answer this many seconds after the last one says as much about the clock's speed as
/// everything learned before it.
const LEARNING: i64 = 600;

/// How often the servers are asked when all is well.
const CALM: Duration = Duration::from_secs(300);
/// How often while there is an error worth hurrying for.
const BUSY: Duration = Duration::from_secs(64);
const WORTH_HURRYING: i64 = 20_000_000;
/// How soon after setting the clock, or when nobody answers. Doubles each time.
const SOON: Duration = Duration::from_secs(15);

/// What we know about the clock so far.
#[derive(Debug, Default)]
pub struct Steering {
    /// The speed that keeps this PC's clock right by itself.
    drift: i64,
    known: Option<Known>,
    /// How many times in a row the servers didn't agree on anything.
    silent: u32,
}

#[derive(Debug)]
struct Known {
    /// When the servers last told us something, and how far off that could be.
    at: Duration,
    margin: i64,
    /// The error that should be left now.
    left: i64,
    /// How fast it is being worked away, and since when.
    speed: i64,
    since: Duration,
}

impl Steering {
    /// Call this before asking the servers. It ends the correction that was under way, and returns
    /// the speed that keeps this PC's clock right by itself.
    pub fn coast(&mut self, now: Duration) -> i64 {
        if let Some(known) = &mut self.known {
            known.left -= over(known.speed, now.saturating_sub(known.since));
            known.speed = 0;
            known.since = now;
        }
        self.drift
    }

    /// Takes what the servers agreed on, if anything, and decides what to do.
    pub fn plan(&mut self, agreed: Option<Sample>, now: Duration) -> Plan {
        self.coast(now);
        let large = if self.known.is_none() {
            LARGE_AT_FIRST
        } else {
            LARGE
        };
        if let Some(sample) = agreed {
            self.silent = 0;
            self.learn(sample, now);
        } else {
            self.silent += 1;
        }
        let again = |times: u32| CALM.min(SOON * 2u32.pow(times.min(5)));
        let Some(known) = &mut self.known else {
            return Plan {
                set: None,
                speed: self.drift,
                wait: again(self.silent.saturating_sub(1)),
            };
        };
        if known.left.abs() >= large {
            return Plan {
                set: Some(std::mem::take(&mut known.left)),
                speed: self.drift,
                wait: SOON,
            };
        }
        let wait = match self.silent {
            0 if known.left.abs() > WORTH_HURRYING => BUSY,
            0 => CALM,
            times => again(times - 1),
        };
        let wanted = self.drift + known.left / wait.as_secs() as i64;
        let speed = wanted.clamp(-FASTEST, FASTEST);
        known.speed = speed - self.drift;
        Plan {
            set: None,
            speed,
            wait,
        }
    }

    /// The PC was asleep, so the time may be off by any amount now.
    pub fn slept(&mut self) {
        self.known = None;
        self.silent = 0;
    }

    fn learn(&mut self, sample: Sample, now: Duration) {
        if let Some(known) = &self.known {
            let age = now.saturating_sub(known.at);
            let doubt = known.margin + over(DOUBT, age);
            let surprise = sample.offset - known.left;
            // More than both could be wrong means that someone else changed the clock.
            if surprise.abs() <= sample.margin + doubt {
                if sample.margin > doubt {
                    // We know better ourselves.
                    return;
                }
                let age = age.as_secs() as i64;
                let faster = surprise * age / (age * age + LEARNING * LEARNING);
                self.drift = (self.drift + faster).clamp(-WORST_DRIFT, WORST_DRIFT);
            }
        }
        self.known = Some(Known {
            at: now,
            margin: sample.margin,
            left: sample.offset,
            speed: 0,
            since: now,
        });
    }
}

/// How much a speed adds up to.
fn over(speed: i64, time: Duration) -> i64 {
    (i128::from(speed) * time.as_nanos() as i128 / 1_000_000_000) as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agree::agree;

    const MS: i64 = 1_000_000;

    const fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    /// Offset and margin in milliseconds.
    const fn ms(offset: i64, margin: i64) -> Option<Sample> {
        Some(Sample {
            offset: offset * MS,
            margin: margin * MS,
        })
    }

    const fn speed(speed: i64, wait: u64) -> Plan {
        Plan {
            set: None,
            speed,
            wait: secs(wait),
        }
    }

    /// A clock that was right a moment ago.
    fn settled() -> Steering {
        let mut steering = Steering::default();
        steering.plan(ms(0, 10), secs(0));
        steering
    }

    #[test]
    fn a_tiny_error_is_spread_over_five_minutes() {
        // 15 ms in 300 seconds is 50 microseconds each second.
        let plan = Steering::default().plan(ms(15, 10), secs(0));
        assert_eq!(plan, speed(50_000, 300));
    }

    #[test]
    fn a_small_error_is_worked_away_faster() {
        // 32 ms in 64 seconds is half a millisecond each second.
        assert_eq!(
            Steering::default().plan(ms(32, 10), secs(0)),
            speed(500_000, 64)
        );
        assert_eq!(
            Steering::default().plan(ms(-32, 10), secs(0)),
            speed(-500_000, 64)
        );
    }

    #[test]
    fn the_clock_is_never_changed_by_more_than_a_millisecond_a_second() {
        for (offset, expected) in [(499, 1_000_000), (-499, -1_000_000)] {
            assert_eq!(settled().plan(ms(offset, 10), secs(0)), speed(expected, 64));
        }
    }

    /// Windows starts and wakes up with the time from a clock that only counts whole seconds. That
    /// was a jump anyway, so finishing it at once is better than minutes of being wrong.
    #[test]
    fn a_clock_that_just_started_or_woke_up_is_set_for_a_small_error_too() {
        let mut woken = settled();
        woken.slept();
        for mut steering in [Steering::default(), woken] {
            assert_eq!(steering.plan(None, secs(0)).set, None);
            let plan = steering.plan(ms(385, 10), secs(15));
            assert_eq!((plan.set, plan.speed), (Some(385 * MS), 0));
            // Only the first time.
            assert_eq!(steering.plan(ms(385, 10), secs(30)).set, None);
        }
        for (offset, set) in [(50, true), (-50, true), (49, false), (-49, false)] {
            let plan = Steering::default().plan(ms(offset, 10), secs(0));
            assert_eq!(plan.set.is_some(), set, "{offset}");
        }
    }

    #[test]
    fn a_large_error_sets_the_clock_once() {
        let years = 26 * 365 * 86_400_000;
        for offset in [500, -500, 1_332, years, -years] {
            let mut steering = Steering::default();
            let first = steering.plan(ms(offset, 10), secs(0));
            assert_eq!(first.set, Some(offset * MS));
            assert_eq!((first.speed, first.wait), (0, secs(15)));
            // The next look finds it nearly right.
            steering.coast(secs(15));
            assert_eq!(steering.plan(ms(3, 10), secs(15)).set, None, "{offset}");
        }
    }

    #[test]
    fn a_clock_that_was_set_is_not_set_again_when_nobody_answers() {
        let mut steering = Steering::default();
        assert!(steering.plan(ms(1_332, 10), secs(0)).set.is_some());
        assert_eq!(steering.plan(None, secs(15)), speed(0, 15));
    }

    #[test]
    fn the_correction_ends_when_the_error_is_gone() {
        let mut steering = Steering::default();
        assert_eq!(steering.plan(ms(32, 10), secs(0)).speed, 500_000);
        assert_eq!(steering.coast(secs(64)), 0);
        // Nobody answers, so nothing new is known. All 32 ms were already worked away.
        assert_eq!(steering.plan(None, secs(64)), speed(0, 15));
    }

    #[test]
    fn a_correction_goes_on_while_the_servers_are_silent() {
        let mut steering = settled();
        steering.plan(ms(100, 10), secs(0));
        steering.coast(secs(64));
        // 64 of the 100 ms are done. 36 more would need 2.4 ms a second, so it stays at the most.
        assert_eq!(steering.plan(None, secs(64)), speed(1_000_000, 15));
        steering.coast(secs(79));
        // 21 left, over 30 seconds.
        assert_eq!(steering.plan(None, secs(79)), speed(700_000, 30));
    }

    #[test]
    fn a_silent_network_is_asked_less_and_less() {
        let mut steering = Steering::default();
        let mut waits = |agreed| {
            steering.coast(secs(0));
            steering.plan(agreed, secs(0)).wait.as_secs()
        };
        let silent: Vec<u64> = (0..7).map(|_| waits(None)).collect();
        assert_eq!(silent, [15, 30, 60, 120, 240, 300, 300]);
        assert_eq!(waits(ms(0, 10)), 300);
        assert_eq!(waits(None), 15);
    }

    /// The network is often slow to come back too, and the time may be far off.
    #[test]
    fn after_sleep_the_servers_are_asked_often_again() {
        let mut steering = Steering::default();
        for _ in 0..6 {
            steering.plan(None, secs(0));
        }
        steering.slept();
        assert_eq!(steering.plan(None, secs(0)).wait, secs(15));
    }

    #[test]
    fn a_vaguer_answer_does_not_replace_a_better_one() {
        let mut steering = Steering::default();
        steering.plan(ms(0, 10), secs(0));
        steering.coast(secs(300));
        assert_eq!(steering.plan(ms(60, 100), secs(300)), speed(0, 300));
    }

    /// The clock drifts, so what we knew hours ago is worth less than a vague answer now.
    #[test]
    fn a_vague_answer_counts_when_the_better_one_is_old() {
        let mut steering = Steering::default();
        steering.plan(ms(0, 10), secs(0));
        steering.coast(secs(7200));
        assert!(steering.plan(ms(60, 100), secs(7200)).speed > 0);
    }

    /// Someone moved the clock by hand. That says nothing about how fast it runs.
    #[test]
    fn a_clock_changed_by_someone_else_is_corrected_without_learning_from_it() {
        let mut steering = Steering::default();
        steering.plan(ms(0, 10), secs(0));
        steering.coast(secs(300));
        let plan = steering.plan(ms(300, 100), secs(300));
        assert_eq!(plan, speed(1_000_000, 64));
        assert_eq!(steering.coast(secs(364)), 0);
    }

    #[test]
    fn learns_how_fast_this_clock_runs() {
        let mut steering = Steering::default();
        // Every time, the clock has lost another 6 ms in 300 seconds: 20 microseconds a second.
        let (mut offset, mut at) = (0.0, 0);
        for _ in 0..40 {
            let agreed = Sample {
                offset: offset as i64,
                margin: 10 * MS,
            };
            let plan = steering.plan(Some(agreed), secs(at));
            let wait = plan.wait.as_secs();
            offset += (20_000 - plan.speed) as f64 * wait as f64;
            at += wait;
            steering.coast(secs(at));
        }
        let learned = steering.coast(secs(at));
        assert!((learned - 20_000).abs() < 500, "{learned}");
    }

    /// Two very vague answers would make it 0.75 ms a second. No real clock is that bad.
    #[test]
    fn never_believes_that_this_clock_is_worse_than_any_real_one() {
        for (offset, most) in [(900, 500_000), (-900, -500_000)] {
            let mut steering = Steering::default();
            steering.plan(ms(0, 1_000), secs(0));
            steering.plan(ms(offset, 1_000), secs(600));
            assert_eq!(steering.coast(secs(600)), most);
        }
    }

    #[test]
    fn after_sleep_the_time_is_forgotten_but_not_the_speed() {
        let mut steering = Steering::default();
        steering.plan(ms(0, 10), secs(0));
        steering.coast(secs(3600));
        steering.plan(ms(72, 20), secs(3600));
        let learned = steering.coast(secs(3600));
        assert!(learned > 0);
        steering.slept();
        // Vaguer than what we knew, but what we knew no longer counts.
        let plan = steering.plan(ms(-40, 90), secs(3601));
        assert_eq!(plan, speed(learned - 625_000, 64));
        assert_eq!(steering.coast(secs(3601)), learned);
    }

    /// Repeatable random numbers from 0 to 1.
    struct Random(u64);
    impl Random {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// What phase 1 has to achieve: within 50 ms for a week. The clock runs slow or fast and changes
    /// with the temperature, answers come late or not at all, one server lies, and the network is
    /// gone for hours.
    #[test]
    fn a_week_stays_within_50_ms() {
        for (seed, slow_by) in [
            (1, 23_000.0),
            (2, -23_000.0),
            (3, 60_000.0),
            (4, -100_000.0),
        ] {
            let (mut steering, mut random) = (Steering::default(), Random(seed));
            // How far the clock is behind. It starts 1.3 seconds ahead.
            let (mut behind, mut worst, mut at) = (-1_300.0 * MS as f64, 0.0f64, 0.0f64);
            let mut sets = 0;
            while at < 7.0 * 86_400.0 {
                steering.coast(Duration::from_secs_f64(at));
                let offline = (300_000.0..307_200.0).contains(&at);
                let mut answers = Vec::new();
                for server in 0..4 {
                    if offline || random.next() < 0.03 {
                        continue;
                    }
                    // Mostly quick, sometimes very late, and unevenly split between there and back.
                    let late = if random.next() < 0.1 { 250.0 } else { 40.0 };
                    let margin = (15.0 + late * random.next()) * MS as f64;
                    let error = margin * 0.6 * (random.next() - 0.5);
                    let lie = if server == 3 { 86_400e9 } else { 0.0 };
                    answers.push(Sample {
                        offset: (behind + error + lie) as i64,
                        margin: margin as i64,
                    });
                }
                let plan = steering.plan(agree(&answers), Duration::from_secs_f64(at));
                if let Some(by) = plan.set {
                    behind -= by as f64;
                    sets += 1;
                }
                let warmth = 3_000.0 * (at / 86_400.0 * std::f64::consts::TAU).sin();
                let wait = plan.wait.as_secs_f64();
                behind += (slow_by + warmth - plan.speed as f64) * wait;
                at += wait;
                // The first quarter of an hour is for getting there.
                if at > 900.0 {
                    worst = worst.max(behind.abs() / MS as f64);
                }
            }
            println!("clock off by {slow_by} ns/s: at worst {worst:.1} ms");
            assert!(worst < 50.0, "{slow_by}: {worst} ms");
            assert_eq!(sets, 1);
        }
    }
}
