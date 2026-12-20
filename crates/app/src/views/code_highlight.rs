//! Bridges `aio-code`'s OpenIDEA `HighlightEngine` (`tree-sitter 0.25`) into `gpui-base`'s
//! parser-independent `InputHighlighter` seam so `gpui-component::input::Editor` gets native
//! multi-language syntax highlighting and folding without conflicting with `gpui-component`'s
//! optional `tree-sitter 0.27` feature.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use aio_code::ide_core::LanguageId;
use aio_code::{HighlightEngine, HighlightSpan, theme_token_name};
use gpui::{Context, HighlightStyle, SharedString, Window};
use gpui_base::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
    InputHighlighterFactory,
};
use ropey::Rope;

/// Creates an `InputHighlighterFactory` backed by OpenIDEA's shared `HighlightEngine`.
#[allow(dead_code)]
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
    spans: Vec<HighlightSpan>,
    folds: Vec<FoldRange>,
}

impl OpenIdeaInputHighlighter {
    pub fn new(engine: Arc<HighlightEngine>, language: LanguageId) -> Self {
        let language_name = SharedString::from(language.as_str().to_owned());
        Self {
            engine,
            language,
            language_name,
            spans: Vec::new(),
            folds: Vec::new(),
        }
    }

    /// Recomputes syntax highlight spans and (optionally) fold ranges for `text`.
    pub fn reparse(&mut self, text: &str, folding: bool) {
        self.spans = self.engine.highlight(&self.language, text);
        self.folds = if folding {
            self.engine
                .syntax()
                .folding(&self.language, text)
                .into_iter()
                .filter(|f| f.end_line >= f.start_line)
                .map(|f| FoldRange::new(f.start_line as usize, f.end_line as usize))
                .collect()
        } else {
            Vec::new()
        };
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
        let mut out = Vec::new();
        let mut cursor = range.start;

        // Skip spans ending at or before `range.start` via binary search.
        let first_idx = self
            .spans
            .partition_point(|span| span.bytes.end <= range.start);
        for span in &self.spans[first_idx..] {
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

impl InputHighlighter for OpenIdeaInputHighlighter {
    fn language(&self) -> SharedString {
        self.language_name.clone()
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        let full_text = text.to_string();
        self.reparse(&full_text, folding);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        self.styled_runs(range, resolver)
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<FoldRange> {
        self.folds.clone()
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
            !hl.folds.is_empty(),
            "expected foldable class/method ranges from OpenIDEA Syntax"
        );
    }
}
