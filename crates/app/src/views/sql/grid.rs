//! Virtual-scrolling result grid (`TableDelegate`) for SQL query results and table data pages.
//!
//! Supports DataGrip / IDEA-style multi-row selection:
//! - Click `#` row number: select full row
//! - Click & drag across rows: select contiguous row range
//! - `Shift + Click`: extend selection range from anchor row
//! - `Ctrl / Cmd + Click`: toggle individual row in selection
//! - `Ctrl / Cmd + A`: select all loaded rows
//! - `Ctrl / Cmd + C`: copy selected rows (or single focused cell) using the active Data Extractor

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use aio_db::ide_db::{QueryResult, ResultColumn};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, SharedString, Stateful, Styled, Window, div, px, rgba,
};
use gpui_component::table::{Column, ColumnSort, TableDelegate, TableState};

use crate::theme::{
    BG_ACTIVE, EDITOR_FG, SYN_NUMBER, TEXT_MUTED, TEXT_PRIMARY, c, is_light_theme, text_caption,
    text_micro,
};

/// Callback invoked when the user clicks a sortable column header in a server-paged Table Data view.
pub type RemoteSortHandler = Arc<dyn Fn(String, ColumnSort, &mut Window, &mut App) + 'static>;

const CELL_PREVIEW_CACHE_CAP: usize = 8192;

/// Cheap, zero-row-copy snapshot of a result grid ready to be materialized and formatted
/// on a background worker thread without blocking the GPUI UI thread.
pub struct SqlExportSnapshot {
    columns: Vec<ResultColumn>,
    rows: Arc<Vec<Vec<Option<String>>>>,
    /// Underlying data row indices in displayed order, or `None` for all rows in original order.
    row_indices: Option<Vec<usize>>,
}

impl SqlExportSnapshot {
    pub fn row_count(&self) -> usize {
        self.row_indices
            .as_ref()
            .map_or_else(|| self.rows.len(), Vec::len)
    }

    pub fn into_query_result(self) -> QueryResult {
        let rows: Vec<Vec<Option<String>>> = match self.row_indices {
            Some(indices) => indices
                .into_iter()
                .filter_map(|idx| self.rows.get(idx).cloned())
                .collect(),
            None => match Arc::try_unwrap(self.rows) {
                Ok(owned) => owned,
                Err(shared) => (*shared).clone(),
            },
        };
        QueryResult {
            statement: String::new(),
            columns: self.columns,
            rows,
            affected: None,
            has_more: false,
            elapsed_ms: 0.0,
            execution_ms: 0.0,
            truncated: Vec::new(),
        }
    }
}

/// Backing delegate for `gpui-component`'s virtual-scrolling `DataTable`.
pub struct SqlResultTableDelegate {
    columns: Vec<Column>,
    col_types: Vec<String>,
    /// Shared immutable backing rows moved directly from `QueryResult` (zero clone on load).
    rows: Arc<Vec<Vec<Option<String>>>>,
    /// Optional indirection permutation applied by local column sorting.
    row_order: Option<Vec<usize>>,
    /// Bounded cache of `(formatted_preview, is_numeric)` keyed by `(data_row_ix, data_col_ix)`.
    cell_cache: HashMap<(usize, usize), (SharedString, bool)>,
    row_offset: usize,
    remote_sort: Option<RemoteSortHandler>,
    selected_rows: BTreeSet<usize>,
    selection_anchor: Option<usize>,
    row_selection_mode: bool,
    is_dragging: bool,
}

impl SqlResultTableDelegate {
    pub fn empty() -> Self {
        Self {
            columns: Vec::new(),
            col_types: Vec::new(),
            rows: Arc::new(Vec::new()),
            row_order: None,
            cell_cache: HashMap::new(),
            row_offset: 0,
            remote_sort: None,
            selected_rows: BTreeSet::new(),
            selection_anchor: None,
            row_selection_mode: false,
            is_dragging: false,
        }
    }

    pub fn from_result(
        result: QueryResult,
        row_offset: usize,
        remote_sort: Option<RemoteSortHandler>,
        active_sort: Option<(&str, ColumnSort)>,
    ) -> Self {
        let mut columns = Vec::with_capacity(result.columns.len() + 1);
        let mut col_types = Vec::with_capacity(result.columns.len() + 1);

        // Fixed left row-number column (#) pinned cleanly on the left with subtle separator
        columns.push(
            Column::new("#", "#")
                .width(px(44.0))
                .min_width(px(36.0))
                .max_width(px(80.0))
                .fixed_left()
                .resizable(false)
                .movable(false)
                .selectable(false),
        );
        col_types.push(String::new());

        for (col_ix, col) in result.columns.iter().enumerate() {
            let max_sample_chars = result
                .rows
                .iter()
                .take(40)
                .filter_map(|r| r.get(col_ix).and_then(|c| c.as_deref()))
                .map(|s| s.chars().count().min(48))
                .max()
                .unwrap_or(0);
            let header_chars = col.name.chars().count()
                + if col.type_name.is_empty() {
                    3
                } else {
                    col.type_name.chars().count() + 5
                };
            let chars = header_chars.max(max_sample_chars).clamp(10, 44);
            let width_px = (chars as f32 * 8.2 + 30.0).clamp(112.0, 360.0);

            let mut column =
                Column::new(SharedString::from(col.name.clone()), SharedString::from(col.name.clone()))
                    .width(px(width_px))
                    .min_width(px(84.0))
                    .max_width(px(640.0))
                    .sortable();
            if let Some((sort_col, sort_dir)) = active_sort
                && col.name == sort_col
            {
                column.sort = Some(sort_dir);
            }
            columns.push(column);
            col_types.push(col.type_name.clone());
        }

        Self {
            columns,
            col_types,
            rows: Arc::new(result.rows),
            row_order: None,
            cell_cache: HashMap::new(),
            row_offset,
            remote_sort,
            selected_rows: BTreeSet::new(),
            selection_anchor: None,
            row_selection_mode: false,
            is_dragging: false,
        }
    }

    #[inline]
    fn data_row_ix(&self, display_row_ix: usize) -> Option<usize> {
        match &self.row_order {
            Some(order) => order.get(display_row_ix).copied(),
            None => (display_row_ix < self.rows.len()).then_some(display_row_ix),
        }
    }

    pub fn cell_text(&self, row_ix: usize, col_ix: usize) -> Option<String> {
        if col_ix == 0 {
            return Some((self.row_offset + row_ix + 1).to_string());
        }
        let data_ix = self.data_row_ix(row_ix)?;
        self.rows
            .get(data_ix)
            .and_then(|r| r.get(col_ix - 1))
            .map(|c| c.clone().unwrap_or_else(|| "NULL".to_owned()))
    }

    /// Updates multi-row selection on left mouse down over `(row_ix, col_ix)`.
    pub fn handle_cell_mouse_down(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        shift: bool,
        ctrl_or_cmd: bool,
    ) {
        if row_ix >= self.rows.len() {
            return;
        }
        if shift {
            let anchor = self.selection_anchor.unwrap_or(row_ix);
            let (start, end) = (anchor.min(row_ix), anchor.max(row_ix));
            if !ctrl_or_cmd {
                self.selected_rows.clear();
            }
            for r in start..=end {
                self.selected_rows.insert(r);
            }
            self.row_selection_mode = true;
            self.is_dragging = false;
        } else if ctrl_or_cmd {
            if !self.selected_rows.remove(&row_ix) {
                self.selected_rows.insert(row_ix);
            }
            self.selection_anchor = Some(row_ix);
            self.row_selection_mode = !self.selected_rows.is_empty();
            self.is_dragging = false;
        } else {
            self.selected_rows.clear();
            self.selected_rows.insert(row_ix);
            self.selection_anchor = Some(row_ix);
            self.row_selection_mode = col_ix == 0;
            self.is_dragging = true;
        }
    }

    /// Extends contiguous row selection while dragging across rows with left mouse button held.
    pub fn handle_row_mouse_move(&mut self, row_ix: usize, left_pressed: bool) -> bool {
        if !self.is_dragging {
            return false;
        }
        if !left_pressed {
            self.is_dragging = false;
            return false;
        }
        if row_ix >= self.rows.len() {
            return false;
        }
        let anchor = self.selection_anchor.unwrap_or(row_ix);
        let (start, end) = (anchor.min(row_ix), anchor.max(row_ix));
        if start == end && !self.row_selection_mode {
            return false;
        }
        let expected_len = end - start + 1;
        if self.row_selection_mode
            && self.selected_rows.len() == expected_len
            && self.selected_rows.first().copied() == Some(start)
            && self.selected_rows.last().copied() == Some(end)
        {
            return false;
        }
        self.selected_rows.clear();
        for r in start..=end {
            self.selected_rows.insert(r);
        }
        self.row_selection_mode = true;
        true
    }

    pub fn handle_row_mouse_up(&mut self) {
        self.is_dragging = false;
    }

    pub fn select_all_rows(&mut self) {
        self.selected_rows = (0..self.rows.len()).collect();
        self.selection_anchor = (!self.rows.is_empty()).then_some(0);
        self.row_selection_mode = !self.rows.is_empty();
        self.is_dragging = false;
    }

    pub fn clear_row_selection(&mut self) {
        self.selected_rows.clear();
        self.selection_anchor = None;
        self.row_selection_mode = false;
        self.is_dragging = false;
    }

    pub fn selected_row_indices(&self) -> Vec<usize> {
        self.selected_rows.iter().copied().collect()
    }

    pub fn selected_row_count(&self) -> usize {
        if self.row_selection_mode || self.selected_rows.len() > 1 {
            self.selected_rows.len()
        } else {
            0
        }
    }

    pub fn is_row_selection_mode(&self) -> bool {
        self.row_selection_mode || self.selected_rows.len() > 1
    }

    fn is_row_highlighted(&self, row_ix: usize) -> bool {
        self.is_row_selection_mode() && self.selected_rows.contains(&row_ix)
    }

    /// Captures a lightweight `Arc`-backed export snapshot (zero row cloning on the UI thread)
    /// preserving current displayed/sorted row order.
    pub fn export_snapshot(&self, row_indices: Option<&[usize]>) -> SqlExportSnapshot {
        let columns: Vec<ResultColumn> = self
            .columns
            .iter()
            .skip(1)
            .enumerate()
            .map(|(i, col)| ResultColumn {
                name: col.name.to_string(),
                type_name: self.col_types.get(i + 1).cloned().unwrap_or_default(),
            })
            .collect();
        let resolved_indices = match row_indices {
            Some(display_indices) => Some(
                display_indices
                    .iter()
                    .filter_map(|&idx| self.data_row_ix(idx))
                    .collect(),
            ),
            None => self.row_order.clone(),
        };
        SqlExportSnapshot {
            columns,
            rows: Arc::clone(&self.rows),
            row_indices: resolved_indices,
        }
    }

    fn cached_cell_display(&mut self, data_row_ix: usize, data_col_ix: usize) -> Option<(SharedString, bool)> {
        let key = (data_row_ix, data_col_ix);
        if let Some(hit) = self.cell_cache.get(&key) {
            return Some(hit.clone());
        }
        let val = self
            .rows
            .get(data_row_ix)
            .and_then(|r| r.get(data_col_ix))
            .and_then(|c| c.as_deref())?;
        // Skip float parsing on long text/JSON blobs; no valid numeric cell exceeds 64 bytes.
        let is_numeric = !val.is_empty() && val.len() <= 64 && val.parse::<f64>().is_ok();
        let preview = SharedString::from(format_sql_cell_preview(val, 256));
        if self.cell_cache.len() >= CELL_PREVIEW_CACHE_CAP {
            self.cell_cache.clear();
        }
        self.cell_cache.insert(key, (preview.clone(), is_numeric));
        Some((preview, is_numeric))
    }
}

impl TableDelegate for SqlResultTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        self.columns.get(col_ix).cloned().unwrap_or_default()
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        if col_ix == 0 {
            return;
        }
        self.clear_row_selection();
        for (ix, col) in self.columns.iter_mut().enumerate() {
            if ix == 0 {
                continue;
            }
            col.sort = Some(if ix == col_ix {
                sort
            } else {
                ColumnSort::Default
            });
        }
        if let Some(handler) = &self.remote_sort {
            let col_name = self.columns[col_ix].name.to_string();
            handler(col_name, sort, window, cx);
            return;
        }
        let data_col = col_ix - 1;
        match sort {
            ColumnSort::Ascending | ColumnSort::Descending => {
                // Precompute strictly totally-ordered keys in O(N) so Rust 2024 driftsort can
                // never panic on mixed numeric/alphanumeric or NaN strings (strict weak order).
                let keys: Vec<CellSortKey<'_>> = self
                    .rows
                    .iter()
                    .map(|row| CellSortKey::from_cell(row.get(data_col)))
                    .collect();
                let mut order: Vec<usize> = (0..self.rows.len()).collect();
                if sort == ColumnSort::Ascending {
                    order.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
                } else {
                    order.sort_by(|&a, &b| keys[b].cmp(&keys[a]));
                }
                self.row_order = Some(order);
            }
            ColumnSort::Default => {
                self.row_order = None;
            }
        }
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<gpui::Div> {
        let highlighted = self.is_row_highlighted(row_ix);
        let row_bg = if is_light_theme() {
            rgba(0x2563EB24)
        } else {
            rgba(0x2F6FD846)
        };
        div()
            .id(("sql-row", row_ix))
            .when(highlighted, |d| d.bg(row_bg))
            .on_mouse_move(cx.listener(move |state, ev: &MouseMoveEvent, _, cx| {
                let left = ev.pressed_button == Some(MouseButton::Left);
                if state.delegate_mut().handle_row_mouse_move(row_ix, left) {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|state, _: &MouseUpEvent, _, _| {
                    state.delegate_mut().handle_row_mouse_up();
                }),
            )
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if col_ix == 0 {
            return div()
                .w_full()
                .h_full()
                .flex()
                .items_center()
                .justify_end()
                .font_family("JetBrains Mono")
                .text_size(text_micro())
                .text_color(c(TEXT_MUTED))
                .child("#")
                .into_any_element();
        }

        let name = self
            .columns
            .get(col_ix)
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let type_name = self.col_types.get(col_ix).cloned().unwrap_or_default();

        div()
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .gap_1p5()
            .overflow_hidden()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(text_caption())
                    .line_height(crate::theme::lh_caption())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(c(TEXT_PRIMARY))
                    .child(name),
            )
            .child(if type_name.is_empty() {
                div().into_any_element()
            } else {
                div()
                    .flex_shrink_0()
                    .font_family("JetBrains Mono")
                    .text_size(text_micro())
                    .text_color(c(TEXT_MUTED))
                    .child(type_name)
                    .into_any_element()
            })
            .into_any_element()
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let highlighted = self.is_row_highlighted(row_ix);
        let on_down = cx.listener(move |state, ev: &MouseDownEvent, _, cx| {
            let ctrl_or_cmd = ev.modifiers.control || ev.modifiers.platform;
            state.delegate_mut().handle_cell_mouse_down(
                row_ix,
                col_ix,
                ev.modifiers.shift,
                ctrl_or_cmd,
            );
            cx.notify();
        });

        if col_ix == 0 {
            return div()
                .w_full()
                .h_full()
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_end()
                .font_family("JetBrains Mono")
                .text_size(text_micro())
                .text_color(if highlighted {
                    c(TEXT_PRIMARY)
                } else {
                    c(TEXT_MUTED)
                })
                .on_mouse_down(MouseButton::Left, on_down)
                .child(format!("{}", self.row_offset + row_ix + 1))
                .into_any_element();
        }

        let display_cell = self
            .data_row_ix(row_ix)
            .and_then(|data_ix| self.cached_cell_display(data_ix, col_ix - 1));
        match display_cell {
            Some((preview, is_numeric)) => div()
                .w_full()
                .h_full()
                .flex()
                .items_center()
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, on_down)
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .truncate()
                        .font_family("JetBrains Mono")
                        .text_size(text_caption())
                        .text_color(if is_numeric {
                            c(SYN_NUMBER)
                        } else {
                            c(EDITOR_FG)
                        })
                        .child(preview),
                )
                .into_any_element(),
            None => div()
                .w_full()
                .h_full()
                .flex()
                .items_center()
                .on_mouse_down(MouseButton::Left, on_down)
                .child(
                    div()
                        .px_1p5()
                        .py(px(0.5))
                        .rounded_sm()
                        .bg(c(BG_ACTIVE))
                        .font_family("JetBrains Mono")
                        .text_size(text_micro())
                        .text_color(c(TEXT_MUTED))
                        .child("NULL"),
                )
                .into_any_element(),
        }
    }
}

/// Builds a bounded single-line preview for table cells so multi-KB/MB JSON or TEXT
/// payloads are never copied and shaped in full on every frame before `.truncate()`.
fn format_sql_cell_preview(val: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(val.len().min(max_chars.saturating_mul(2)));
    let mut count = 0usize;
    let mut chars = val.chars();
    while let Some(ch) = chars.next() {
        if count >= max_chars {
            out.push('…');
            break;
        }
        match ch {
            '\r' => {
                if chars.as_str().starts_with('\n') {
                    let _ = chars.next();
                }
                out.push_str(" ↵ ");
            }
            '\n' => out.push_str(" ↵ "),
            other => out.push(other),
        }
        count += 1;
    }
    out
}

/// Strictly totally-ordered sort key (`Null < FiniteNum < Text`) so mixed numeric/text
/// columns and `NaN`/`inf` strings never violate transitivity in `slice::sort_by`.
#[derive(Debug, Clone, Copy)]
enum CellSortKey<'a> {
    Null,
    FiniteNum(f64),
    Text(&'a str),
}

impl<'a> CellSortKey<'a> {
    fn from_cell(cell: Option<&'a Option<String>>) -> Self {
        let Some(raw) = cell.and_then(|v| v.as_deref()) else {
            return Self::Null;
        };
        if !raw.is_empty()
            && raw.len() <= 64
            && let Ok(n) = raw.parse::<f64>()
            && n.is_finite()
        {
            return Self::FiniteNum(n);
        }
        Self::Text(raw)
    }

    fn rank(self) -> u8 {
        match self {
            Self::Null => 0,
            Self::FiniteNum(_) => 1,
            Self::Text(_) => 2,
        }
    }
}

impl PartialEq for CellSortKey<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for CellSortKey<'_> {}

impl PartialOrd for CellSortKey<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CellSortKey<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        match (*self, *other) {
            (Self::Null, Self::Null) => Ordering::Equal,
            (Self::FiniteNum(a), Self::FiniteNum(b)) => a.total_cmp(&b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (a, b) => a.rank().cmp(&b.rank()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_delegate() -> SqlResultTableDelegate {
        let qr = QueryResult {
            statement: "SELECT id, name FROM users".into(),
            columns: vec![
                ResultColumn {
                    name: "id".into(),
                    type_name: "INT".into(),
                },
                ResultColumn {
                    name: "name".into(),
                    type_name: "VARCHAR".into(),
                },
            ],
            rows: vec![
                vec![Some("1".into()), Some("a".into())],
                vec![Some("2".into()), Some("b".into())],
                vec![Some("3".into()), Some("c".into())],
                vec![Some("4".into()), Some("d".into())],
            ],
            affected: None,
            has_more: false,
            elapsed_ms: 1.0,
            execution_ms: 1.0,
            truncated: Vec::new(),
        };
        SqlResultTableDelegate::from_result(qr, 0, None, None)
    }

    #[test]
    fn remote_sort_restores_column_sort_indicator_on_reload() {
        let qr = QueryResult {
            statement: "SELECT id, created_at FROM t".into(),
            columns: vec![
                ResultColumn {
                    name: "id".into(),
                    type_name: "INT".into(),
                },
                ResultColumn {
                    name: "created_at".into(),
                    type_name: "TIMESTAMP".into(),
                },
            ],
            rows: vec![],
            affected: None,
            has_more: false,
            elapsed_ms: 1.0,
            execution_ms: 1.0,
            truncated: Vec::new(),
        };
        let d = SqlResultTableDelegate::from_result(
            qr,
            0,
            None,
            Some(("created_at", ColumnSort::Descending)),
        );
        // Column 0 is the row-number column; data columns start at index 1.
        assert_eq!(d.columns[1].sort, Some(ColumnSort::Default));
        assert_eq!(d.columns[2].sort, Some(ColumnSort::Descending));
    }

    #[test]
    fn sorted_export_snapshot_and_cell_cache_preserve_display_order() {
        let mut d = sample_delegate();
        let mut order: Vec<usize> = (0..d.rows.len()).collect();
        order.reverse();
        d.row_order = Some(order);

        assert_eq!(d.cell_text(0, 1).as_deref(), Some("4"));
        assert_eq!(d.cell_text(3, 1).as_deref(), Some("1"));
        assert_eq!(d.cached_cell_display(0, 0), Some((SharedString::from("1"), true)));
        assert_eq!(d.cached_cell_display(0, 1), Some((SharedString::from("a"), false)));

        let snap = d.export_snapshot(None);
        assert_eq!(snap.row_count(), 4);
        let qr = snap.into_query_result();
        assert_eq!(qr.rows[0][0].as_deref(), Some("4"));
        assert_eq!(qr.rows[3][0].as_deref(), Some("1"));

        let sub = d.export_snapshot(Some(&[0, 2])).into_query_result();
        assert_eq!(sub.rows.len(), 2);
        assert_eq!(sub.rows[0][0].as_deref(), Some("4"));
        assert_eq!(sub.rows[1][0].as_deref(), Some("2"));
    }

    #[test]
    fn mixed_numeric_text_and_nan_cells_satisfy_strict_total_order() {
        let cells: Vec<Option<String>> = vec![
            Some("10".into()),
            Some("1a".into()),
            Some("2".into()),
            Some("NaN".into()),
            Some("inf".into()),
            None,
            Some("-3.5".into()),
        ];
        let keys: Vec<CellSortKey<'_>> = cells
            .iter()
            .map(|c| CellSortKey::from_cell(Some(c)))
            .collect();
        // Verify transitivity and antisymmetry across all triples.
        for &a in &keys {
            for &b in &keys {
                assert_eq!(a.cmp(&b), b.cmp(&a).reverse());
                for &c in &keys {
                    if a <= b && b <= c {
                        assert!(a <= c);
                    }
                }
            }
        }
        let mut order: Vec<usize> = (0..cells.len()).collect();
        order.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
        let sorted: Vec<Option<&str>> = order.into_iter().map(|i| cells[i].as_deref()).collect();
        assert_eq!(
            sorted,
            vec![
                None,
                Some("-3.5"),
                Some("2"),
                Some("10"),
                Some("1a"),
                Some("NaN"),
                Some("inf"),
            ]
        );
    }

    #[test]
    fn shift_ctrl_and_drag_select_rows_and_extract_subset() {
        let mut d = sample_delegate();
        // Plain click on data cell enters single-cell mode with anchor 0
        d.handle_cell_mouse_down(0, 1, false, false);
        assert_eq!(d.selected_row_indices(), vec![0]);
        assert!(!d.is_row_selection_mode());

        // Dragging down to row 2 expands to contiguous row selection 0..=2
        assert!(d.handle_row_mouse_move(2, true));
        assert!(d.is_row_selection_mode());
        assert_eq!(d.selected_row_indices(), vec![0, 1, 2]);
        d.handle_row_mouse_up();

        // Ctrl+Click toggles row 1 off and row 3 on
        d.handle_cell_mouse_down(1, 1, false, true);
        d.handle_cell_mouse_down(3, 1, false, true);
        assert_eq!(d.selected_row_indices(), vec![0, 2, 3]);

        // Extracted QueryResult contains exactly rows 0, 2, 3 in ascending order
        let sub = d
            .export_snapshot(Some(&d.selected_row_indices()))
            .into_query_result();
        assert_eq!(sub.rows.len(), 3);
        assert_eq!(sub.rows[0][0].as_deref(), Some("1"));
        assert_eq!(sub.rows[1][0].as_deref(), Some("3"));
        assert_eq!(sub.rows[2][0].as_deref(), Some("4"));

        // Shift+Click from anchor 3 back to 1 selects 1..=3
        d.handle_cell_mouse_down(1, 1, true, false);
        assert_eq!(d.selected_row_indices(), vec![1, 2, 3]);

        // Select all & clear
        d.select_all_rows();
        assert_eq!(d.selected_row_count(), 4);
        d.clear_row_selection();
        assert_eq!(d.selected_row_count(), 0);
    }
}
