//! Deciding which servers to believe.

use crate::reply::Sample;

/// How many servers have to agree before the clock is touched.
pub const NEEDED: usize = 3;

/// Finds the time that at least three servers agree on, and returns the most exact of their
/// answers. `None` means the clock should be left alone. Pass at most one answer for each server.
pub fn agree(samples: &[Sample]) -> Option<Sample> {
    // An honest server's range, offset give or take margin, always holds the truth. So look for the
    // point that most ranges hold. One of them has to begin there, which leaves few points to try.
    let mut best: Vec<&Sample> = Vec::new();
    let mut unclear = false;
    for start in samples {
        let point = start.offset - start.margin;
        let group: Vec<_> = samples
            .iter()
            .filter(|s| (s.offset - point).abs() <= s.margin)
            .collect();
        if group.len() > best.len() {
            best = group;
            unclear = false;
        } else if group.len() == best.len() && group != best {
            // Another group just as large: someone is wrong, and we can't tell who.
            unclear = true;
        }
    }
    if unclear || best.len() < NEEDED {
        return None;
    }
    best.into_iter().min_by_key(|s| s.margin).copied()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::{
        recorded::RECORDED,
        reply::{Stamp, read},
    };

    /// Offset and margin in milliseconds.
    const fn ms(offset: i64, margin: i64) -> Sample {
        Sample {
            offset: offset * 1_000_000,
            margin: margin * 1_000_000,
        }
    }
    const HOUR: i64 = 3_600_000;

    #[test]
    fn four_that_agree_give_the_most_exact_answer() {
        let answers = [ms(120, 40), ms(125, 15), ms(118, 60), ms(130, 20)];
        assert_eq!(agree(&answers), Some(ms(125, 15)));
    }

    #[test]
    fn one_wrong_server_is_outvoted_even_if_it_sounds_exact() {
        for wrong in [HOUR, -HOUR, 400] {
            let answers = [ms(120, 40), ms(wrong, 1), ms(125, 30), ms(118, 60)];
            assert_eq!(agree(&answers), Some(ms(125, 30)), "{wrong}");
        }
    }

    #[test]
    fn one_silent_server_does_not_matter() {
        let answers = [ms(120, 40), ms(125, 30), ms(118, 60)];
        assert_eq!(agree(&answers), Some(ms(125, 30)));
    }

    #[test]
    fn two_are_never_enough() {
        assert_eq!(agree(&[]), None);
        assert_eq!(agree(&[ms(120, 40)]), None);
        assert_eq!(agree(&[ms(120, 40), ms(120, 40)]), None);
    }

    #[test]
    fn two_against_two_changes_nothing() {
        let answers = [ms(120, 40), ms(125, 30), ms(HOUR, 40), ms(HOUR + 5, 30)];
        assert_eq!(agree(&answers), None);
    }

    #[test]
    fn two_against_one_changes_nothing() {
        assert_eq!(agree(&[ms(120, 40), ms(125, 30), ms(HOUR, 40)]), None);
    }

    /// Two vague answers fit both 0 and 300, so there are two groups of three and no way to choose.
    #[test]
    fn vague_answers_can_not_settle_a_disagreement() {
        let answers = [ms(150, 400), ms(150, 400), ms(0, 10), ms(300, 10)];
        assert_eq!(agree(&answers), None);
    }

    /// Each fits its neighbour, but there is no moment that all three allow.
    #[test]
    fn a_chain_of_neighbours_is_not_agreement() {
        assert_eq!(agree(&[ms(0, 30), ms(50, 30), ms(100, 30)]), None);
    }

    #[test]
    fn the_order_does_not_matter() {
        let expected = Some(ms(125, 15));
        let mut answers = [ms(120, 40), ms(HOUR, 5), ms(125, 15), ms(118, 60)];
        for _ in 0..answers.len() {
            answers.rotate_left(1);
            assert_eq!(agree(&answers), expected, "{answers:?}");
            let mut reversed = answers;
            reversed.reverse();
            assert_eq!(agree(&reversed), expected, "{reversed:?}");
        }
    }

    #[test]
    fn a_clock_years_off_is_fine_when_three_say_so() {
        let years = 26 * 365 * 24 * HOUR;
        let answers = [ms(years, 40), ms(years + 9, 30), ms(years - 5, 50)];
        assert_eq!(agree(&answers), Some(ms(years + 9, 30)));
    }

    /// The whole way, from recorded answers to one number. Meta's was the most exact.
    #[test]
    fn real_servers_agree() {
        let answers: Vec<Sample> = RECORDED
            .iter()
            .map(|r| {
                let round_trip = Duration::from_nanos(r.round_trip);
                read(&r.bytes(), r.nonce, Stamp(r.sent), round_trip).unwrap()
            })
            .collect();
        let meta = RECORDED.iter().find(|r| r.server == "Meta").unwrap();
        let agreed = agree(&answers).unwrap();
        assert!((agreed.offset - meta.offset).abs() < 10, "{agreed:?}");
    }
}
