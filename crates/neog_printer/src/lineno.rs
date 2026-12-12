//! Incremental ASCII line-number formatting.
//!
//! Consecutive lines print consecutive numbers, so the formatter keeps the digits of the last
//! number and bumps them in place. A jump (or the first line) reloads through `itoa`.

/// Size of the digit buffer. `u64::MAX` has 20 digits, so 24 always leaves room to carry.
const BUF_LEN: usize = 24;

/// `BUF_LEN` as the `u8` stored in `start`.
const BUF_END: u8 = 24;

const _: () = assert!(BUF_LEN == BUF_END as usize);

/// Formats line numbers, reusing the digits of the previous number when `target == current + 1`.
#[derive(Debug, Clone)]
pub struct LineNumberFormatter {
    buf: [u8; BUF_LEN],
    start: u8,
    current: u64,
}

impl Default for LineNumberFormatter {
    fn default() -> Self {
        Self::new()
    }
}

impl LineNumberFormatter {
    /// A formatter that holds no number yet.
    pub const fn new() -> Self {
        Self {
            buf: [0; BUF_LEN],
            start: BUF_END,
            current: 0,
        }
    }

    /// Forgets the last number, so the next call reloads through `itoa`.
    pub fn reset(&mut self) {
        self.current = 0;
    }

    /// The last number formatted, or 0 when none is held.
    pub fn current(&self) -> u64 {
        self.current
    }

    /// The decimal digits of `target`.
    pub fn format(&mut self, target: u64) -> &[u8] {
        assert!(usize::from(self.start) <= BUF_LEN);
        if self.current != 0 && self.current == target {
            // The digits are already loaded.
        } else if self.current != 0 && self.current.checked_add(1) == Some(target) {
            self.increment();
        } else {
            self.load(target);
        }
        self.current = target;
        let digits = &self.buf[usize::from(self.start)..];
        assert!(!digits.is_empty());
        digits
    }

    /// Writes `target` through `itoa`, right-aligned in the buffer.
    fn load(&mut self, target: u64) {
        let mut scratch = itoa::Buffer::new();
        let digits = scratch.format(target).as_bytes();
        assert!(digits.len() <= BUF_LEN);
        let start = BUF_LEN - digits.len();
        assert!(!digits.is_empty() && digits.iter().all(u8::is_ascii_digit));
        self.buf[start..].copy_from_slice(digits);
        self.start = u8::try_from(start).unwrap_or(0);
        assert_eq!(
            usize::from(self.start),
            start,
            "the start index fits a byte"
        );
    }

    /// Adds one to the held digits, carrying through every trailing 9.
    fn increment(&mut self) {
        let start = usize::from(self.start);
        assert!(start < BUF_LEN, "digits are loaded before they are bumped");
        assert!(
            self.buf[start..].iter().all(u8::is_ascii_digit),
            "the buffer holds digits"
        );
        let mut index = BUF_LEN;
        while index > start {
            index -= 1;
            if self.buf[index] == b'9' {
                self.buf[index] = b'0';
            } else {
                self.buf[index] += 1;
                return;
            }
        }
        assert!(start > 0, "a u64 never fills the buffer");
        self.start -= 1;
        self.buf[start - 1] = b'1';
        assert!(
            self.buf[start..].iter().all(|&digit| digit == b'0'),
            "a carry leaves zeros"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequential_numbers_match_to_string() {
        let mut formatter = LineNumberFormatter::new();
        for number in 1..=12_000_u64 {
            assert_eq!(formatter.format(number), number.to_string().as_bytes());
        }
    }

    #[test]
    fn carries_grow_the_number() {
        let mut formatter = LineNumberFormatter::new();
        for (before, after) in [
            (9, "10"),
            (99, "100"),
            (999, "1000"),
            (9_999_999_999, "10000000000"),
        ] {
            assert_eq!(formatter.format(before), before.to_string().as_bytes());
            assert_eq!(formatter.format(before + 1), after.as_bytes());
        }
    }

    #[test]
    fn jumps_and_resets_reload() {
        let mut formatter = LineNumberFormatter::new();
        assert_eq!(formatter.format(5), b"5");
        assert_eq!(formatter.format(1000), b"1000");
        assert_eq!(formatter.format(7), b"7");
        assert_eq!(formatter.format(7), b"7");
        formatter.reset();
        assert_eq!(formatter.current(), 0);
        assert_eq!(formatter.format(8), b"8");
        assert_eq!(formatter.format(9), b"9");
        assert_eq!(formatter.format(10), b"10");
    }

    #[test]
    fn extreme_values_format() {
        let mut formatter = LineNumberFormatter::new();
        assert_eq!(
            formatter.format(u64::MAX - 1),
            (u64::MAX - 1).to_string().as_bytes()
        );
        assert_eq!(formatter.format(u64::MAX), u64::MAX.to_string().as_bytes());
        assert_eq!(formatter.format(u64::MAX), u64::MAX.to_string().as_bytes());
        assert_eq!(formatter.format(0), b"0");
        assert_eq!(formatter.format(1), b"1");
    }
}
