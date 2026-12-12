//! The pure-ASCII window check. Engines that are exact only on ASCII text gate on it once
//! per scan window.

use pulp::{Arch, Simd, WithSimd};

/// A `pulp` kernel that reports whether no byte of the slice has its high bit set.
struct AsciiScan<'a>(&'a [u8]);

impl WithSimd for AsciiScan<'_> {
    type Output = bool;

    #[inline]
    fn with_simd<S: Simd>(self, simd: S) -> bool {
        let (vectors, tail) = S::as_simd_u8s(self.0);
        assert_eq!(vectors.len() * S::U8_LANES + tail.len(), self.0.len());
        assert!(tail.len() < S::U8_LANES, "a tail is shorter than a vector");
        let high = simd.splat_u8s(0x80);
        let mut bad = simd.equal_u8s(simd.splat_u8s(0), simd.splat_u8s(1));
        for &vector in vectors {
            bad = simd.or_m8s(bad, simd.greater_than_or_equal_u8s(vector, high));
        }
        simd.first_true_m8s(bad) >= S::M8_LANES && tail.iter().all(u8::is_ascii)
    }
}

/// True when every byte of `haystack` is below 0x80. The CPU feature set is picked at run
/// time, so the scan uses the widest vectors the machine has.
pub fn is_pure_ascii(haystack: &[u8]) -> bool {
    Arch::new().dispatch(AsciiScan(haystack))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_a_high_byte_at_every_offset() {
        let mut buffer = vec![b'a'; 300];
        assert!(is_pure_ascii(&buffer));
        assert!(is_pure_ascii(b""));
        for index in 0..buffer.len() {
            buffer[index] = 0x80;
            assert!(!is_pure_ascii(&buffer), "offset {index}");
            assert!(is_pure_ascii(&buffer[..index]));
            buffer[index] = b'a';
        }
    }

    #[test]
    fn every_length_around_a_vector_is_exact() {
        let bytes = [b'z'; 160];
        for len in 0..bytes.len() {
            assert!(is_pure_ascii(&bytes[..len]));
        }
        assert!(!is_pure_ascii("é".as_bytes()));
    }
}
