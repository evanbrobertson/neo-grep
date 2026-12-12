//! A cheap hasher for the rule-name maps.
//!
//! The keys are file names that come from the user's own ignore files, so a collision attack
//! gains nothing. The standard library's default hasher costs more than the rest of a lookup.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// Multiplier of the mix step: an odd constant with well-spread bits.
const MIX: u64 = 0xf135_7aea_2e62_a9c5;

/// Folds 8 bytes at a time into one word with a multiply.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct NameHasher(u64);

impl NameHasher {
    fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(MIX);
    }
}

impl Hasher for NameHasher {
    fn write(&mut self, bytes: &[u8]) {
        let (words, tail) = bytes.as_chunks::<8>();
        for word in words {
            self.add(u64::from_le_bytes(*word));
        }
        if !tail.is_empty() {
            let mut last = [0_u8; 8];
            last[..tail.len()].copy_from_slice(tail);
            assert!(tail.len() < 8);
            self.add(u64::from_le_bytes(last));
        }
    }

    fn write_usize(&mut self, length: usize) {
        self.add(length as u64);
    }

    fn finish(&self) -> u64 {
        // The multiply leaves its best bits at the top, and the table reads both ends.
        self.0.rotate_left(26)
    }
}

/// A map from file name to rules, hashed with [`NameHasher`].
pub(crate) type NameMap<V> = HashMap<Vec<u8>, V, BuildHasherDefault<NameHasher>>;

#[cfg(test)]
mod tests {
    use std::hash::BuildHasher;

    use super::*;

    fn hash(bytes: &[u8]) -> u64 {
        BuildHasherDefault::<NameHasher>::default().hash_one(bytes)
    }

    #[test]
    fn equal_names_hash_equal_and_near_names_differ() {
        assert_eq!(hash(b"target"), hash(b"target"));
        let names: [&[u8]; 6] = [b"a", b"b", b"ab", b"a\0", b"target", b"targets"];
        for (index, left) in names.iter().enumerate() {
            for right in &names[index + 1..] {
                assert_ne!(hash(left), hash(right), "{left:?} and {right:?}");
            }
        }
    }

    #[test]
    fn a_map_finds_names_of_every_tail_length() {
        let mut map = NameMap::<usize>::default();
        let names: Vec<Vec<u8>> = (1..=24).map(|len| vec![b'x'; len]).collect();
        for (index, name) in names.iter().enumerate() {
            map.insert(name.clone(), index);
        }
        for (index, name) in names.iter().enumerate() {
            assert_eq!(map.get(name.as_slice()), Some(&index));
        }
        assert_eq!(map.get(&b"y"[..]), None);
    }
}
