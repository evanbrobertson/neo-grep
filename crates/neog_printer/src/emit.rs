//! How the standard printer turns one line and its matches into output.

use neog_common::CaptureSlots;

use crate::item::{Item, Meta, Prelude, whole_span};
use crate::standard::StandardPrinter;
use crate::text::{LineView, SpanList, Text};

impl StandardPrinter {
    /// Prints one line: separators and heading first, then the line in the configured shape.
    pub(crate) fn emit(&mut self, item: &Item<'_>, caps: &CaptureSlots, out: &mut Vec<u8>) {
        if self.file.binary.is_some() {
            self.file.suppressed = true;
            return;
        }
        assert!(item.spans_fit(), "spans are relative to the line");
        self.begin_output(out);
        assert!(
            self.file.written,
            "the file heading is out before its first line"
        );
        let spans = if self.cfg.granular {
            item.spans
        } else {
            SpanList::EMPTY
        };
        let meta = Meta {
            number: item.number,
            offset: item.offset,
            multi: item.multi,
        };
        let template = self.cfg.replacement.clone();
        match template {
            Some(template) if !spans.is_empty() => {
                let mut repl = std::mem::take(&mut self.repl);
                let gated = Item { spans, ..*item };
                repl.rebuild(&template, &gated, caps);
                let view = LineView {
                    bytes: &repl.buf,
                    spans: SpanList::from_slice(&repl.spans),
                    original: spans.len(),
                    context: item.context,
                };
                self.emit_view(&meta, &view, out);
                assert!(view.original >= view.spans.len());
                self.repl = repl;
            }
            _ => {
                let view = LineView {
                    bytes: item.line,
                    spans,
                    original: spans.len(),
                    context: item.context,
                };
                self.emit_view(&meta, &view, out);
            }
        }
    }

    /// Adds one chunk of a line with more matches than a call carries. The line prints when
    /// its last chunk arrives.
    pub(crate) fn accumulate(
        &mut self,
        item: &Item<'_>,
        caps: &CaptureSlots,
        last: bool,
        out: &mut Vec<u8>,
    ) {
        if self.file.binary.is_some() {
            self.file.suppressed = true;
            return;
        }
        assert!(item.spans_fit(), "spans are relative to the line");
        if !self.pending.active {
            self.pending.open();
        }
        assert!(self.pending.active);
        for index in 0..item.spans.len() {
            self.pending.spans.push(item.spans.get(index));
        }
        let replacing = self.cfg.replacement.clone();
        if let Some(template) = &replacing {
            self.pending.repl.append(template, item, caps);
        }
        if !last {
            return;
        }
        self.begin_output(out);
        let mut pending = std::mem::take(&mut self.pending);
        let original = pending.spans.len();
        let meta = Meta {
            number: item.number,
            offset: item.offset,
            multi: item.multi,
        };
        let view = if replacing.is_some() {
            pending.repl.finish(item.line);
            LineView {
                bytes: &pending.repl.buf,
                spans: SpanList::from_slice(&pending.repl.spans),
                original,
                context: item.context,
            }
        } else {
            LineView {
                bytes: item.line,
                spans: SpanList::from_slice(&pending.spans),
                original,
                context: item.context,
            }
        };
        assert!(view.original >= view.spans.len());
        self.emit_view(&meta, &view, out);
        pending.active = false;
        assert!(!pending.active, "a printed line closes the pending chunks");
        self.pending = pending;
    }

    /// Chooses the output shape for a line.
    fn emit_view(&mut self, meta: &Meta, view: &LineView<'_>, out: &mut Vec<u8>) {
        let before = out.len();
        assert!(
            view.original >= view.spans.len(),
            "replacement never adds matches"
        );
        if meta.multi {
            self.emit_multi(meta, view, out);
        } else if view.spans.is_empty() {
            self.write_prelude(out, &prelude(view, meta, meta.offset, None));
            Text::new(&self.cfg).write_line(out, view);
        } else if self.cfg.only_matching {
            self.emit_only_matching(meta, view, out);
        } else if self.cfg.per_match {
            self.emit_per_match(meta, view, out);
        } else {
            let column = u64::from(view.spans.get(0).start_bytes.0) + 1;
            self.write_prelude(out, &prelude(view, meta, meta.offset, Some(column)));
            Text::new(&self.cfg).write_colored_line(out, view);
        }
        assert!(
            meta.multi || out.len() > before,
            "every line writes something; a block may be empty after a replacement"
        );
    }

    /// `-o`: one line per match, with the match alone as its text.
    fn emit_only_matching(&mut self, meta: &Meta, view: &LineView<'_>, out: &mut Vec<u8>) {
        assert!(!view.spans.is_empty(), "-o prints matches, so there is one");
        let before = out.len();
        for index in 0..view.spans.len() {
            let (start, end) = view.spans.bounds(index);
            assert!(end <= view.bytes.len(), "a match lies inside its line");
            let column = u64::try_from(start).unwrap_or(u64::MAX).saturating_add(1);
            let offset = meta.offset.saturating_add(column - 1);
            self.write_prelude(out, &prelude(view, meta, offset, Some(column)));
            let piece = &view.bytes[start..end];
            let span = [whole_span(piece.len())];
            let sub = LineView {
                bytes: piece,
                spans: SpanList::from_slice(&span),
                original: view.original,
                context: view.context,
            };
            Text::new(&self.cfg).write_colored_line(out, &sub);
        }
        assert!(out.len() > before, "every match writes a line");
    }

    /// `--vimgrep`: the whole line once per match, colouring that match only.
    fn emit_per_match(&mut self, meta: &Meta, view: &LineView<'_>, out: &mut Vec<u8>) {
        assert!(
            !view.spans.is_empty(),
            "--vimgrep prints matches, so there is one"
        );
        let before = out.len();
        for index in 0..view.spans.len() {
            let span = [view.spans.get(index)];
            assert!(span[0].end_bytes.to_usize() <= view.bytes.len());
            let column = u64::from(span[0].start_bytes.0) + 1;
            let offset = meta.offset.saturating_add(column - 1);
            self.write_prelude(out, &prelude(view, meta, offset, Some(column)));
            let sub = LineView {
                spans: SpanList::from_slice(&span),
                ..*view
            };
            // Without match colour `rg` falls back to the plain line, which sees every match.
            let line = if self.cfg.color && !self.cfg.palette.matched.is_none() {
                &sub
            } else {
                view
            };
            Text::new(&self.cfg).write_colored_line(out, line);
        }
        assert!(out.len() > before, "every match writes a line");
    }
}

/// The prelude fields for a line.
fn prelude(view: &LineView<'_>, meta: &Meta, offset: u64, column: Option<u64>) -> Prelude {
    assert!(column != Some(0), "columns are one-based");
    assert!(
        offset >= meta.offset,
        "a match never starts before its line"
    );
    Prelude {
        context: view.context,
        number: meta.number,
        offset,
        column,
    }
}
