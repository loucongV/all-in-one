//! Bridges `aio-code`'s OpenIDEA `HighlightEngine` (`tree-sitter 0.25`) into `gpui-base`'s
//! parser-independent `InputHighlighter` seam so `gpui-component::input::Editor` gets native
//! multi-language syntax highlighting and folding without conflicting with `gpui-component`'s
//! optional `tree-sitter 0.27` feature.
//!
//! Incremental edits (typing / holding Backspace) shift cached highlight spans in-place in O(N)
//! microseconds on the UI thread and debounce full Tree-sitter reparsing onto the background
//! executor so rapid key-repeat stays locked at 60fps even in multi-thousand-line files.

use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use aio_code::ide_core::LanguageId;
use aio_code::{HighlightEngine, HighlightSpan, theme_token_name};
use gpui::{Context, HighlightStyle, SharedString, Task, Window};
use gpui_base::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
    InputHighlighterFactory,
};
use ropey::Rope;

/// Maximum buffer size parsed synchronously on initial load (`edit == None`); larger files
/// parse asynchronously so opening large sources never stalls the UI thread.
const SYNC_INITIAL_PARSE_MAX_BYTES: usize = 24 * 1024;
/// Debounce window for incremental Tree-sitter reparsing during typing or key-repeat (e.g. Backspace).
const INCREMENTAL_REPARSE_DEBOUNCE_MS: u64 = 75;

#[derive(Default)]
struct HighlightSnapshot {
    spans: Vec<HighlightSpan>,
    folds: Vec<FoldRange>,
}

/// Creates an `InputHighlighterFactory` backed by OpenIDEA's shared `HighlightEngine`.
pub fn openidea_highlighter_factory(engine: Arc<HighlightEngine>) -> InputHighlighterFactory {
    Rc::new(move |language: &str| {
        let lang_id = LanguageId::new(language);
        if !engine.syntax().supports(&lang_id) {
            return None;
        }
        Some(Box::new(OpenIdeaInputHighlighter::new(
            Arc::clone(&engine),
            lang_id,
        )) as Box<dyn InputHighlighter>)
    })
}

/// Per-editor `InputHighlighter` holding the latest cached highlight spans and fold ranges.
pub struct OpenIdeaInputHighlighter {
    engine: Arc<HighlightEngine>,
    language: LanguageId,
    language_name: SharedString,
    snapshot: Arc<RwLock<HighlightSnapshot>>,
    reparse_seq: Arc<AtomicU64>,
    _reparse_task: Option<Task<()>>,
}

impl OpenIdeaInputHighlighter {
    pub fn new(engine: Arc<HighlightEngine>, language: LanguageId) -> Self {
        let language_name = SharedString::from(language.as_str().to_owned());
        Self {
            engine,
            language,
            language_name,
            snapshot: Arc::new(RwLock::new(HighlightSnapshot::default())),
            reparse_seq: Arc::new(AtomicU64::new(0)),
            _reparse_task: None,
        }
    }

    /// Synchronously recomputes syntax highlight spans and (optionally) fold ranges for `text`.
    pub fn reparse(&mut self, text: &str, folding: bool) {
        let next = compute_highlight_snapshot(&self.engine, &self.language, text, folding);
        if let Ok(mut guard) = self.snapshot.write() {
            *guard = next;
        }
    }

    fn schedule_background_reparse(
        &mut self,
        folding: bool,
        debounce_ms: u64,
        cx: &mut Context<EditorState>,
    ) {
        let seq = self.reparse_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let seq_ref = Arc::clone(&self.reparse_seq);
        let engine = Arc::clone(&self.engine);
        let language = self.language.clone();
        let snapshot_slot = Arc::clone(&self.snapshot);

        self._reparse_task = Some(cx.spawn(async move |editor, cx| {
            if debounce_ms > 0 {
                cx.background_executor()
                    .timer(Duration::from_millis(debounce_ms))
                    .await;
            }
            if seq_ref.load(Ordering::Acquire) != seq {
                return;
            }
            let Ok(text_snapshot) = editor.read_with(cx, |state, _| state.text().to_string())
            else {
                return;
            };
            let next = cx
                .background_executor()
                .spawn(async move {
                    compute_highlight_snapshot(&engine, &language, &text_snapshot, folding)
                })
                .await;
            if seq_ref.load(Ordering::Acquire) != seq {
                return;
            }
            if let Ok(mut guard) = snapshot_slot.write() {
                *guard = next;
            }
            let _ = editor.update(cx, |_, cx| cx.notify());
        }));
    }

    /// Projects cached spans onto ordered, non-overlapping style runs covering `range` completely,
    /// fulfilling `InputHighlighter::styles`'s contract.
    pub fn styled_runs(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        if range.start >= range.end {
            return Vec::new();
        }
        let Ok(guard) = self.snapshot.read() else {
            return vec![(range.clone(), HighlightStyle::default())];
        };
        let mut out = Vec::new();
        let mut cursor = range.start;

        // Skip spans ending at or before `range.start` via binary search.
        let first_idx = guard
            .spans
            .partition_point(|span| span.bytes.end <= range.start);
        for span in &guard.spans[first_idx..] {
            if span.bytes.start >= range.end {
                break;
            }
            let seg_start = span.bytes.start.max(cursor);
            let seg_end = span.bytes.end.min(range.end);
            if seg_start > cursor {
                out.push((cursor..seg_start, HighlightStyle::default()));
            }
            if seg_end > seg_start {
                let style = resolver
                    .style(theme_token_name(span.kind))
                    .unwrap_or_default();
                out.push((seg_start..seg_end, style));
                cursor = seg_end;
            }
        }
        if cursor < range.end {
            out.push((cursor..range.end, HighlightStyle::default()));
        }
        out
    }
}

fn compute_highlight_snapshot(
    engine: &HighlightEngine,
    language: &LanguageId,
    text: &str,
    folding: bool,
) -> HighlightSnapshot {
    let spans = engine.highlight(language, text);
    let folds = if folding {
        engine
            .syntax()
            .folding(language, text)
            .into_iter()
            .filter(|f| f.end_line >= f.start_line)
            .map(|f| FoldRange::new(f.start_line as usize, f.end_line as usize))
            .collect()
    } else {
        Vec::new()
    };
    HighlightSnapshot { spans, folds }
}

/// Adjusts cached byte-range highlight spans in place after a single edit so existing syntax
/// colors stay aligned during rapid key-repeat without blocking the UI thread on Tree-sitter.
fn shift_spans_for_edit(spans: &mut Vec<HighlightSpan>, edit: &InputEdit) {
    let start = edit.start_byte;
    let old_end = edit.old_end_byte;
    let new_end = edit.new_end_byte;
    let delta = new_end as isize - old_end as isize;

    let first_affected = spans.partition_point(|span| span.bytes.end <= start);
    if first_affected >= spans.len() {
        return;
    }

    let mut write_idx = first_affected;
    for read_idx in first_affected..spans.len() {
        let mut span = spans[read_idx].clone();
        if span.bytes.start >= old_end {
            let shifted_start = (span.bytes.start as isize + delta).max(0) as usize;
            let shifted_end = (span.bytes.end as isize + delta).max(shifted_start as isize) as usize;
            if shifted_end > shifted_start {
                span.bytes = shifted_start..shifted_end;
                spans[write_idx] = span;
                write_idx += 1;
            }
        } else if span.bytes.start < start {
            // Preserve the untouched prefix of a token whose tail was edited/deleted.
            span.bytes.end = start;
            if span.bytes.end > span.bytes.start {
                spans[write_idx] = span;
                write_idx += 1;
            }
        }
        // Spans starting inside `[start, old_end)` are dropped until the debounced reparse lands.
    }
    spans.truncate(write_idx);
}

impl InputHighlighter for OpenIdeaInputHighlighter {
    fn language(&self) -> SharedString {
        self.language_name.clone()
    }

    fn update(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        folding: bool,
        _window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        if let Some(edit) = edit {
            if let Ok(mut guard) = self.snapshot.write() {
                shift_spans_for_edit(&mut guard.spans, &edit);
            }
            self.schedule_background_reparse(folding, INCREMENTAL_REPARSE_DEBOUNCE_MS, cx);
            return;
        }

        // Initial load / full replacement (`edit == None`): keep small files instant on frame 1,
        // push large files to background immediately so opening large files never hitches.
        if text.len() <= SYNC_INITIAL_PARSE_MAX_BYTES {
            self.reparse_seq.fetch_add(1, Ordering::AcqRel);
            self._reparse_task = None;
            let full_text = text.to_string();
            self.reparse(&full_text, folding);
        } else {
            self.schedule_background_reparse(folding, 0, cx);
        }
    }

    fn update_batch(
        &mut self,
        edits: &[(InputEdit, Rope)],
        folding: bool,
        _window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        if edits.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.snapshot.write() {
            for (edit, _) in edits {
                shift_spans_for_edit(&mut guard.spans, edit);
            }
        }
        self.schedule_background_reparse(folding, INCREMENTAL_REPARSE_DEBOUNCE_MS, cx);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        self.styled_runs(range, resolver)
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<FoldRange> {
        self.snapshot
            .read()
            .map(|guard| guard.folds.clone())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aio_code::ide_language::Syntax;

    struct StubResolver;

    impl HighlightStyleResolver for StubResolver {
        fn style(&self, name: &str) -> Option<HighlightStyle> {
            let color = match name {
                "keyword" => gpui::rgb(0x569cd6).into(),
                "string" => gpui::rgb(0xce9178).into(),
                "comment" => gpui::rgb(0x6a9955).into(),
                "type" => gpui::rgb(0x4ec9b0).into(),
                _ => return None,
            };
            Some(HighlightStyle {
                color: Some(color),
                ..Default::default()
            })
        }
    }

    #[test]
    fn styled_runs_cover_requested_range_and_emit_folds_for_java() {
        let engine = Arc::new(HighlightEngine::new(Arc::new(Syntax::new())));
        let mut hl = OpenIdeaInputHighlighter::new(engine, LanguageId::new("java"));
        let src = "public class Demo {\n    // 注释\n    String greet() {\n        return \"你好\";\n    }\n}\n";
        hl.reparse(src, true);

        let runs = hl.styled_runs(&(0..src.len()), &StubResolver);
        assert!(!runs.is_empty());
        assert_eq!(runs.first().unwrap().0.start, 0);
        assert_eq!(runs.last().unwrap().0.end, src.len());
        for pair in runs.windows(2) {
            assert_eq!(pair[0].0.end, pair[1].0.start, "runs must be contiguous");
        }
        assert!(
            runs.iter().any(|(_, st)| st.color.is_some()),
            "expected colored syntax runs"
        );
        assert!(
            !hl.snapshot.read().unwrap().folds.is_empty(),
            "expected Java class/method folds"
        );
    }

    #[test]
    fn shifts_cached_spans_on_backspace_deletion_without_breaking_contiguity() {
        let engine = Arc::new(HighlightEngine::new(Arc::new(Syntax::new())));
        let mut hl = OpenIdeaInputHighlighter::new(engine, LanguageId::new("java"));
        let src = "public class Demo {\n    String name = \"hello\";\n}\n";
        hl.reparse(src, false);

        // Simulate deleting 6 bytes (`name =`) via Backspace repeat inside line 1.
        let del_start = src.find("name =").unwrap();
        let del_end = del_start + 6;
        let after = format!("{}{}", &src[..del_start], &src[del_end..]);
        let edit = InputEdit {
            start_byte: del_start,
            old_end_byte: del_end,
            new_end_byte: del_start,
            start_position: gpui_base::input::Point::new(0, 0),
            old_end_position: gpui_base::input::Point::new(0, 0),
            new_end_position: gpui_base::input::Point::new(0, 0),
        };
        shift_spans_for_edit(&mut hl.snapshot.write().unwrap().spans, &edit);

        let runs = hl.styled_runs(&(0..after.len()), &StubResolver);
        assert_eq!(runs.first().unwrap().0.start, 0);
        assert_eq!(runs.last().unwrap().0.end, after.len());
        for pair in runs.windows(2) {
            assert_eq!(pair[0].0.end, pair[1].0.start, "runs must stay contiguous");
        }
        // The `"hello"` string literal after the deletion must still have shifted cleanly.
        let hello_pos = after.find("\"hello\"").unwrap();
        assert!(
            runs.iter()
                .any(|(r, st)| r.start == hello_pos && st.color.is_some()),
            "expected shifted string highlight at byte {hello_pos}"
        );
    }
}
