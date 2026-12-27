//! A set of the chunks of one disk.

/// One bit for each chunk, and how many are set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunks {
    words: Vec<u64>,
    chunks: u64,
    count: u64,
}

impl Chunks {
    pub fn none(chunks: u64) -> Self {
        Self {
            words: vec![0; chunks.div_ceil(64) as usize],
            chunks,
            count: 0,
        }
    }

    pub fn all(chunks: u64) -> Self {
        let mut set = Self::none(chunks);
        set.add_run(0, chunks);
        set
    }

    pub fn count(&self) -> u64 {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn has(&self, chunk: u64) -> bool {
        self.words[(chunk / 64) as usize] & (1 << (chunk % 64)) != 0
    }

    pub fn add(&mut self, chunk: u64) {
        assert!(chunk < self.chunks, "chunk {chunk} is past the disk's end");
        let word = &mut self.words[(chunk / 64) as usize];
        let bit = 1 << (chunk % 64);
        self.count += u64::from(*word & bit == 0);
        *word |= bit;
    }

    pub fn remove(&mut self, chunk: u64) {
        let word = &mut self.words[(chunk / 64) as usize];
        let bit = 1 << (chunk % 64);
        self.count -= u64::from(*word & bit != 0);
        *word &= !bit;
    }

    pub fn add_run(&mut self, first: u64, count: u64) {
        for chunk in first..first + count {
            self.add(chunk);
        }
    }

    pub fn add_all(&mut self, other: &Self) {
        assert_eq!(self.chunks, other.chunks, "sets of different disks");
        self.count = 0;
        for (word, more) in self.words.iter_mut().zip(&other.words) {
            *word |= more;
            self.count += u64::from(word.count_ones());
        }
    }

    pub fn clear(&mut self) {
        self.words.fill(0);
        self.count = 0;
    }

    /// Takes everything out, and leaves the set empty.
    pub fn take(&mut self) -> Self {
        std::mem::replace(self, Self::none(self.chunks))
    }

    /// Takes the first run of neighbours at or after chunk `from` out of the set: its first chunk and how many there
    /// are, `most` at the most.
    pub fn take_run(&mut self, from: u64, most: u64) -> Option<(u64, u64)> {
        let first = self.next(from)?;
        let mut count = 0;
        while count < most && first + count < self.chunks && self.has(first + count) {
            let chunk = first + count;
            self.words[(chunk / 64) as usize] &= !(1 << (chunk % 64));
            count += 1;
        }
        self.count -= count;
        Some((first, count))
    }

    fn next(&self, from: u64) -> Option<u64> {
        let mut at = (from / 64) as usize;
        let mut word = self.words.get(at)? & (u64::MAX << (from % 64));
        while word == 0 {
            at += 1;
            word = *self.words.get(at)?;
        }
        Some(at as u64 * 64 + u64::from(word.trailing_zeros()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_come_out_in_order_and_no_longer_than_asked() {
        let mut set = Chunks::none(200);
        for chunk in [0, 62, 63, 64, 65, 66, 199] {
            set.add(chunk);
        }
        set.add(64);
        assert_eq!(set.count(), 7);
        assert_eq!(set.take_run(0, 16), Some((0, 1)));
        assert_eq!(set.take_run(1, 3), Some((62, 3)));
        assert_eq!(set.take_run(65, 16), Some((65, 2)));
        assert_eq!(set.take_run(67, 16), Some((199, 1)));
        assert!(set.is_empty());
        assert_eq!(set.take_run(0, 16), None);
    }

    #[test]
    fn sets_join_and_empty() {
        let mut set = Chunks::none(130);
        set.add_run(10, 5);
        let mut other = Chunks::none(130);
        other.add_run(12, 100);
        set.add_all(&other);
        assert_eq!(set.count(), 102);
        assert_eq!(set.take().count(), 102);
        assert!(set.is_empty());
        assert_eq!(Chunks::all(130).count(), 130);
    }
}
