//! AIO Code Workbench Core — powered by OpenIDEA's standalone Rust crates.
//!
//! Keeps all UI concerns out of this crate (no GPUI dependency) and isolates OpenIDEA's
//! indexing, searching, syntax analysis, and LSP lifecycle behind AIO's workspace and
//! subproject resource governance layer.

pub mod build;
pub mod endpoints;
pub mod git;
pub mod highlight;
pub mod history;
pub mod implementations;
pub mod kernel;
pub mod paths;
pub mod ppt;
pub mod state;
pub mod subproject;
pub mod symbols;
pub mod tree;

pub use build::{
    BuildCommandSpec, BuildConfigStore, BuildErrorLoc, BuildKind, BuildProject, BuildTaskItem,
    MavenModuleInfo, NodePackageManager, ToolchainCandidate, WorkspaceBuildConfig,
    WorkspaceToolchainProbe, build_command_spec, default_maven_lifecycles, discover_build_projects,
    extract_maven_local_repository, macos_posix_login_shell, parse_build_error_location,
    parse_toolchain_probe_output, probe_workspace_toolchains,
};
pub use endpoints::{EndpointEntry, EndpointFramework, EndpointIndex, HttpMethod};
pub use git::{
    DiffHunk, DiffHunkKind, DiffLineKind, DiffOptions, GitBranchItem, GitBranchSummary,
    GitChangeEntry, GitCommitEntry, GitCommitFile, GitFileKind, GitRepoInfo, GitRepoSnapshot,
    GitStashEntry, ParsedDiff, SideBySideCell, SideBySideRow, UnifiedDiffRow,
    compute_inline_diff_ranges, discover_git_repos, parse_unified_diff, revert_hunk_in_text,
};
pub use implementations::{
    GutterNavDirection, GutterNavMarker, find_implementations_in_workspace,
    find_implementations_indexed, find_super_declarations_in_workspace,
    find_super_declarations_indexed, scan_gutter_nav_markers,
};

pub use highlight::{HighlightEngine, HighlightSpan, theme_token_name, utf16_highlights_to_byte_spans};
pub use history::{NavHistory, NavLocation};
pub use kernel::{
    ActiveLspEntry, CodeKernel, DEFAULT_INDEX_EXCLUDES, LspPool, LspPoolConfig, OpenedDoc,
};
pub use symbols::{
    UsageMatch, find_in_file_value_declaration, identifier_at_pos, is_declaration_at_pos,
    navigable_identifier_on_line, read_location_line_preview, read_location_line_preview_cached,
};
pub use paths::{
    compact_posix_path, format_clean_host_path, format_workspace_display_path,
    normalize_comparable_path, strip_windows_extended_prefix, strip_workspace_prefix,
};
pub use ppt::{
    PptAlign, PptArrowDirection, PptBackground, PptColor, PptDeck, PptElement, PptFormat,
    PptParagraph, PptRect, PptRun, PptShapeKind, PptSlide, PptTableCell, PptTableRow,
    PptTextInsets, PptVerticalAlign, is_ppt_path, is_ppt_path_str, parse_pptx_file, ppt_format_of,
    render_ppt_high_fidelity,
};
pub use state::{
    CodeWorkbenchStoreState, CodeWorkspaceState, LoadedFile, SavedCursor, is_external_readonly,
    load_file_text, reload_file_if_changed, save_file_text,
};
pub use subproject::{
    CodeLanguage, SubprojectInfo, SubprojectKey, detect_subproject_root, disambiguate_display_names,
    discover_subprojects,
};
pub use tree::{TreeDirRole, TreeRow, expand_ancestors_to_file, flatten_dir_subtree, flatten_tree};

pub use ide_core;
pub use ide_index;
pub use ide_language;
pub use ide_lsp;
pub use ide_search;
pub use ide_syntax;
pub use ide_text;
pub use ide_tools;
pub use ide_vfs;
