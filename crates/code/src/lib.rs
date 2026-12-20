//! AIO Code Workbench Core — powered by OpenIDEA's standalone Rust crates.
//!
//! Keeps all UI concerns out of this crate (no GPUI dependency) and isolates OpenIDEA's
//! indexing, searching, syntax analysis, and LSP lifecycle behind AIO's workspace and
//! subproject resource governance layer.

pub mod highlight;
pub mod kernel;
pub mod subproject;

pub use highlight::{HighlightEngine, HighlightSpan, theme_token_name, utf16_highlights_to_byte_spans};
pub use kernel::{ActiveLspEntry, CodeKernel, DEFAULT_INDEX_EXCLUDES, LspPool, LspPoolConfig, OpenedDoc};
pub use subproject::{
    CodeLanguage, SubprojectInfo, SubprojectKey, detect_subproject_root, disambiguate_display_names,
    discover_subprojects,
};

pub use ide_core;
pub use ide_index;
pub use ide_language;
pub use ide_lsp;
pub use ide_search;
pub use ide_syntax;
pub use ide_text;
pub use ide_vfs;
