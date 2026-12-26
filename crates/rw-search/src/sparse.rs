//! Lists with a place for every file on the drive that take almost no memory for files that aren't in
//! them.

/// What there is for a file that isn't in the list.
pub const NONE: u32 = u32::MAX;

/// How many files there are in a group.
const GROUP: usize = 64;
/// Lost places are left lying around until there are this many, and they are more than a quarter.
const WORTH_CLEANING: usize = 1 << 12;

/// Room is added in steps of this part of what there is, so that little of it is empty.
const STEP: usize = 16;

/// How much to add for `more`, or 0 if there is enough room.
pub fn step(length: usize, capacity: usize, more: usize) -> usize {
    if capacity - length >= more {
        return 0;
    }
    more.max(length / STEP).max(1024)
}

/// A number for some of the files.
#[derive(Default)]
pub struct Numbers {
    groups: Vec<Group>,
    /// The numbers of all groups. Those of one group are behind each other.
    numbers: Vec<u32>,
    /// How many of them no group uses anymore.
    lost: usize,
}

/// Which files next to each other have a place, as bits, and where the first of those places is.
#[derive(Clone, Copy, Default)]
struct Group {
    files: u64,
    start: u32,
}

impl Group {
    /// Where the number of a file is, or would have to be.
    fn place(&self, file: usize) -> usize {
        let before = self.files & ((1 << file) - 1);
        self.start as usize + before.count_ones() as usize
    }

    fn has(&self, file: usize) -> bool {
        self.files >> file & 1 != 0
    }

    fn len(&self) -> usize {
        self.files.count_ones() as usize
    }
}

impl Numbers {
    pub fn get(&self, file: u32) -> u32 {
        let (group, file) = (file as usize / GROUP, file as usize % GROUP);
        match self.groups.get(group) {
            Some(group) if group.has(file) => self.numbers[group.place(file)],
            _ => NONE,
        }
    }

    pub fn set(&mut self, file: u32, number: u32) {
        let (at, file) = (file as usize / GROUP, file as usize % GROUP);
        let mut group = self.groups.get(at).copied().unwrap_or_default();
        if group.has(file) {
            self.numbers[group.place(file)] = number;
            return;
        }
        if number == NONE {
            return;
        }
        let place = group.place(file);
        let end = group.start as usize + group.len();
        let more = group.len() + 1;
        let (length, capacity) = (self.numbers.len(), self.numbers.capacity());
        self.numbers.reserve_exact(step(length, capacity, more));
        if end == length {
            self.numbers.insert(place, number);
        } else {
            // There is no room behind the group, so it moves to the end.
            self.numbers.extend_from_within(group.start as usize..place);
            self.numbers.push(number);
            self.numbers.extend_from_within(place..end);
            self.lost += group.len();
            group.start = length as u32;
        }
        group.files |= 1 << file;
        if at >= self.groups.len() {
            self.groups.resize(at + 1, Group::default());
        }
        self.groups[at] = group;
        if self.lost > WORTH_CLEANING && self.lost > self.numbers.len() / 4 {
            self.change(|number| number);
        }
    }

    /// Replaces every number, and forgets places that aren't used anymore.
    pub fn change(&mut self, new: impl Fn(u32) -> u32) {
        let mut numbers = vec![];
        for group in &mut self.groups {
            let (old, start) = (*group, numbers.len());
            group.files = 0;
            for file in (0..GROUP).filter(|f| old.has(*f)) {
                let number = self.numbers[old.place(file)];
                if number != NONE {
                    let (length, capacity) = (numbers.len(), numbers.capacity());
                    numbers.reserve_exact(step(length, capacity, 1));
                    numbers.push(new(number));
                    group.files |= 1 << file;
                }
            }
            group.start = start as u32;
        }
        self.numbers = numbers;
        self.lost = 0;
    }

    pub fn bytes(&self) -> usize {
        self.groups.capacity() * size_of::<Group>() + self.numbers.capacity() * 4
    }
}

/// Yes or no for every file.
#[derive(Default)]
pub struct Bits(Vec<u64>);

impl Bits {
    pub fn has(&self, file: u32) -> bool {
        let bits = self.0.get(file as usize / 64);
        bits.is_some_and(|b| b >> (file % 64) & 1 != 0)
    }

    pub fn set(&mut self, file: u32, yes: bool) {
        let at = file as usize / 64;
        if at >= self.0.len() {
            if !yes {
                return;
            }
            self.0.resize(at + 1, 0);
        }
        let bit = 1 << (file % 64);
        if yes {
            self.0[at] |= bit;
        } else {
            self.0[at] &= !bit;
        }
    }

    pub fn bytes(&self) -> usize {
        self.0.capacity() * 8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_kept_and_changed() {
        let mut numbers = Numbers::default();
        for file in [0, 63, 64, 8_000_000] {
            assert_eq!(numbers.get(file), NONE);
            numbers.set(file, file + 1);
        }
        numbers.set(9_000_000, NONE);
        for file in [0, 63, 64, 8_000_000] {
            assert_eq!(numbers.get(file), file + 1);
        }
        assert_eq!(numbers.get(65), NONE);
        numbers.change(|n| if n > 100 { n * 2 } else { NONE });
        assert_eq!(numbers.get(63), NONE);
        assert_eq!(numbers.get(8_000_000), 16_000_002);
        numbers.set(63, 5);
        assert_eq!(numbers.get(63), 5);
        assert_eq!(numbers.get(8_000_000), 16_000_002);
        assert!(numbers.bytes() < 4 << 20);
    }

    /// Compared with a simple list, in an order that goes everywhere.
    #[test]
    fn numbers_survive_any_order_of_changes() {
        let mut numbers = Numbers::default();
        let mut simple = vec![NONE; 2000];
        let mut random = 1u32;
        for step in 0..200_000 {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let file = (random >> 16) % 2000;
            let number = if random >> 8 & 3 == 0 { NONE } else { step };
            numbers.set(file, number);
            simple[file as usize] = number;
            if step % 50_000 == 49_999 {
                numbers.change(|n| n + 1);
                for n in simple.iter_mut().filter(|n| **n != NONE) {
                    *n += 1;
                }
            }
        }
        for (file, number) in simple.iter().enumerate() {
            assert_eq!(numbers.get(file as u32), *number, "{file}");
        }
        assert!(numbers.bytes() < 64 << 10, "{}", numbers.bytes());
    }

    #[test]
    fn scattered_numbers_take_little_memory() {
        let mut numbers = Numbers::default();
        for i in 0..1_000_000 {
            numbers.set(i * 8, i);
        }
        assert!(numbers.bytes() < 8_000_000, "{}", numbers.bytes());
        assert_eq!(numbers.get(8 * 777_777), 777_777);
    }

    #[test]
    fn bits_are_set_and_cleared() {
        let mut bits = Bits::default();
        bits.set(1_000_000, false);
        assert_eq!(bits.bytes(), 0);
        bits.set(65, true);
        bits.set(66, true);
        bits.set(66, false);
        let set: Vec<u32> = (0..1000).filter(|f| bits.has(*f)).collect();
        assert_eq!(set, [65]);
    }
}
