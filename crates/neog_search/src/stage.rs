//! What a chunk search holds back until the whole file is known to hold no NUL.
//!
//! A search that prints lines must not print anything of a file that turns out to be binary,
//! and the sequential loop decides that from NUL bytes anywhere in the file, in windows the
//! chunks cannot know. The workers look for NUL in every chunk they read. The searching thread
//! keeps the bytes the workers wrote for the chunks it takes, instead of passing them on,
//! until the last chunk has no NUL. A bounded amount is kept: when it is full the caller
//! checks the rest of the file for NUL on its own and then passes on what was kept.

use crate::chunk::Piece;

/// The bytes the workers wrote for the chunks taken so far, in file order.
pub(crate) struct ChunkStager {
    held: Vec<Vec<u8>>,
    held_bytes: usize,
    limit_bytes: usize,
}

impl ChunkStager {
    pub fn new(limit_bytes: usize) -> Self {
        assert!(limit_bytes > 0);
        Self {
            held: Vec::new(),
            held_bytes: 0,
            limit_bytes,
        }
    }

    /// Keeps the bytes `piece` holds. The piece, empty of them, can serve another chunk.
    pub fn keep(&mut self, piece: &mut Piece) {
        if piece.output.is_empty() {
            return;
        }
        let bytes = std::mem::take(&mut piece.output);
        self.held_bytes = self.held_bytes.saturating_add(bytes.len());
        self.held.push(bytes);
    }

    /// True when keeping more would pass the limit.
    pub fn is_full(&self) -> bool {
        self.held_bytes >= self.limit_bytes
    }

    /// The kept bytes in file order.
    pub fn into_held(self) -> Vec<Vec<u8>> {
        self.held
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece_with(bytes: &[u8]) -> Piece {
        let mut piece = Piece::default();
        piece.output.extend_from_slice(bytes);
        piece
    }

    #[test]
    fn a_piece_with_nothing_to_report_keeps_nothing() {
        let mut stager = ChunkStager::new(16);
        stager.keep(&mut Piece::default());
        assert!(!stager.is_full());
        assert!(stager.into_held().is_empty());
    }

    #[test]
    fn bytes_are_kept_in_order_and_taken_from_the_piece() {
        let mut stager = ChunkStager::new(1 << 20);
        let mut first = piece_with(b"one\n");
        let mut second = piece_with(b"two\n");
        stager.keep(&mut first);
        stager.keep(&mut second);
        assert!(first.output.is_empty() && second.output.is_empty());
        assert_eq!(stager.into_held(), [b"one\n".to_vec(), b"two\n".to_vec()]);
    }

    #[test]
    fn the_stager_is_full_at_its_limit() {
        let mut stager = ChunkStager::new(8);
        stager.keep(&mut piece_with(b"1234567"));
        assert!(!stager.is_full());
        stager.keep(&mut piece_with(b"8"));
        assert!(stager.is_full());
    }
}
