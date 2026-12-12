//! The standard printer's output for a `-U` block that holds more than one line.
//!
//! A match can cross a line break, so the block prints line by line, and each line looks up the
//! spans that reach it.

use crate::item::{Meta, Prelude};
use crate::standard::StandardPrinter;
use crate::text::{LineView, SpanList, Text};

/// The next line of `bytes` at or after `from`, terminator included.
fn next_line(bytes: &[u8], from: usize, term: u8) -> Option<(usize, usize)> {
    assert!(
        from <= bytes.len() || from == usize::MAX,
        "the cursor stays inside the block"
    );
    if from >= bytes.len() {
        return None;
    }
    let end = memchr::memchr(term, &bytes[from..]).map_or(bytes.len(), |index| from + index + 1);
    assert!(
        end > from && end <= bytes.len(),
        "a line is not empty and fits the block"
    );
    Some((from, end))
}

/// The fields of the prelude of line `count` of a block that starts at `meta`.
fn line_prelude(view: &LineView<'_>, meta: &Meta, at: (u64, u64), column: Option<u64>) -> Prelude {
    assert!(column != Some(0), "columns are one-based");
    assert!(meta.multi, "only a block has a line index");
    Prelude {
        context: view.context,
        number: meta.number.map(|number| number.saturating_add(at.0)),
        offset: meta.offset.saturating_add(at.1),
        column,
    }
}

fn widen(value: usize) -> u64 {
    crate::text::widen(value)
}

impl StandardPrinter {
    /// Prints a multi-line block in the configured shape.
    pub(crate) fn emit_multi(&mut self, meta: &Meta, view: &LineView<'_>, out: &mut Vec<u8>) {
        assert!(meta.multi, "emit_multi is for blocks");
        assert!(
            view.bytes.contains(&self.cfg.term.byte),
            "a block has a terminator"
        );
        let before = out.len();
        if view.spans.is_empty() {
            self.multi_plain(meta, view, out);
        } else if self.cfg.only_matching {
            self.multi_only_matching(meta, view, out);
        } else if self.cfg.per_match {
            self.multi_per_match(meta, view, out);
        } else {
            self.multi_default(meta, view, out);
        }
        assert!(out.len() > before, "a block writes at least one line");
    }

    /// Lines of a block with no match of their own: each prints plain.
    fn multi_plain(&mut self, meta: &Meta, view: &LineView<'_>, out: &mut Vec<u8>) {
        assert!(view.spans.is_empty(), "plain lines have no spans");
        let mut from = 0;
        let mut count = 0_u64;
        while let Some((start, end)) = next_line(view.bytes, from, self.cfg.term.byte) {
            self.write_prelude(out, &line_prelude(view, meta, (count, widen(start)), None));
            let line = LineView {
                bytes: &view.bytes[start..end],
                spans: SpanList::EMPTY,
                original: 0,
                context: view.context,
            };
            Text::new(&self.cfg).write_line(out, &line);
            from = end;
            count += 1;
        }
        assert_eq!(from, view.bytes.len(), "every line of the block printed");
        assert!(count >= 2, "a block has several lines");
    }

    /// Every line of the block, with the matches coloured and the column of the first match.
    fn multi_default(&mut self, meta: &Meta, view: &LineView<'_>, out: &mut Vec<u8>) {
        assert!(!view.spans.is_empty(), "coloured lines have spans");
        let column = widen(view.spans.bounds(0).0) + 1;
        let (mut from, mut count, mut reach) = (0, 0_u64, 0);
        while let Some((start, end)) = next_line(view.bytes, from, self.cfg.term.byte) {
            let at = (count, widen(start));
            self.write_prelude(out, &line_prelude(view, meta, at, Some(column)));
            let text = Text::new(&self.cfg);
            let first = text.trimmed_start(view.bytes, start, end);
            if text.exceeds(end - first) {
                text.write_exceeded(out, view, (first, end));
            } else {
                text.write_matches(out, view, (first, end), &mut reach);
                text.write_term(out);
            }
            from = end;
            count += 1;
        }
        assert_eq!(from, view.bytes.len(), "every line of the block printed");
        assert!(
            count >= 2 && reach <= view.spans.len(),
            "the span cursor stays in the list"
        );
    }

    /// `-o` on a block: each piece of a match that sits on one line prints as its own line.
    fn multi_only_matching(&mut self, meta: &Meta, view: &LineView<'_>, out: &mut Vec<u8>) {
        assert!(!view.spans.is_empty(), "-o prints matches, so there is one");
        let (mut from, mut count, mut reach) = (0, 0_u64, 0);
        while let Some((line_start, line_end)) = next_line(view.bytes, from, self.cfg.term.byte) {
            let body_end =
                line_start + self.cfg.term.content_len(&view.bytes[line_start..line_end]);
            let mut start = Text::new(&self.cfg).trimmed_start(view.bytes, line_start, body_end);
            while start < body_end {
                let (match_start, match_end) = view.spans.bounds(reach);
                if match_end <= start {
                    if reach + 1 < view.spans.len() {
                        reach += 1;
                        continue;
                    }
                    break;
                }
                if start < match_start {
                    start = body_end.min(match_start);
                    continue;
                }
                let upto = body_end.min(match_end);
                let at = (count, widen(match_start));
                let column = widen(match_start) + 1;
                self.write_prelude(out, &line_prelude(view, meta, at, Some(column)));
                self.write_piece(out, view, (start, upto));
                start = upto;
            }
            from = line_end;
            count += 1;
        }
        assert_eq!(
            from,
            view.bytes.len(),
            "every line of the block was visited"
        );
        assert!(
            reach < view.spans.len(),
            "the span cursor stays in the list"
        );
    }

    /// Writes `view.bytes[range]` as a coloured match line of its own.
    fn write_piece(&self, out: &mut Vec<u8>, view: &LineView<'_>, range: (usize, usize)) {
        assert!(
            range.0 < range.1 && range.1 <= view.bytes.len(),
            "a piece is inside the block"
        );
        let before = out.len();
        let text = Text::new(&self.cfg);
        if text.exceeds(range.1 - range.0) {
            text.write_exceeded(out, view, range);
            return;
        }
        let piece = &view.bytes[range.0..range.1];
        if self.cfg.color {
            self.cfg.palette.matched.write(out, piece);
        } else {
            out.extend_from_slice(piece);
        }
        text.write_term(out);
        assert!(out.len() > before, "a piece writes a line");
    }

    /// `--vimgrep` on a block: the first line of each match, with that match coloured.
    fn multi_per_match(&mut self, meta: &Meta, view: &LineView<'_>, out: &mut Vec<u8>) {
        assert!(
            !view.spans.is_empty(),
            "--vimgrep prints matches, so there is one"
        );
        let before = out.len();
        for index in 0..view.spans.len() {
            let (match_start, match_end) = view.spans.bounds(index);
            let (mut from, mut count) = (0, 0_u64);
            while let Some((line_start, line_end)) = next_line(view.bytes, from, self.cfg.term.byte)
            {
                from = line_end;
                if line_start >= match_end {
                    break;
                }
                if line_end <= match_start {
                    count += 1;
                    continue;
                }
                let column = widen(match_start.saturating_sub(line_start)) + 1;
                let at = (count, widen(line_start));
                self.write_prelude(out, &line_prelude(view, meta, at, Some(column)));
                count += 1;
                let range = (line_start, line_end);
                if self.write_match_line_text(out, view, (index, range)) {
                    break;
                }
            }
        }
        assert!(out.len() > before, "a match writes at least its first line");
    }

    /// Writes one line of a block for a single match. Returns true once the line is out.
    fn write_match_line_text(
        &self,
        out: &mut Vec<u8>,
        view: &LineView<'_>,
        target: (usize, (usize, usize)),
    ) -> bool {
        let (index, line) = target;
        assert!(
            index < view.spans.len() && line.0 < line.1,
            "a real match on a real line"
        );
        assert!(line.1 <= view.bytes.len(), "the line is inside the block");
        let matched = view.spans.bounds(index);
        let text = Text::new(&self.cfg);
        let body_end = line.0 + self.cfg.term.content_len(&view.bytes[line.0..line.1]);
        let mut start = text.trimmed_start(view.bytes, line.0, body_end);
        if text.exceeds(body_end - start) {
            let only = [view.spans.get(index)];
            let single = LineView {
                spans: SpanList::from_slice(&only),
                ..*view
            };
            text.write_exceeded(out, &single, (start, body_end));
            return false;
        }
        while start < body_end {
            let upto = if matched.1 <= start {
                body_end
            } else if start < matched.0 {
                body_end.min(matched.0)
            } else {
                body_end.min(matched.1)
            };
            let piece = &view.bytes[start..upto];
            if self.cfg.color && matched.0 <= start && start < matched.1 {
                self.cfg.palette.matched.write(out, piece);
            } else {
                out.extend_from_slice(piece);
            }
            start = upto;
        }
        text.write_term(out);
        assert!(start == body_end, "the whole line was written");
        assert!(
            out.ends_with(self.cfg.term.bytes),
            "a line ends with its terminator"
        );
        true
    }
}
