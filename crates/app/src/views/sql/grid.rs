//! Virtual-scrolling result grid (`TableDelegate`) for SQL query results and table data pages.

use std::cmp::Ordering;
use std::sync::Arc;

use aio_db::ide_db::QueryResult;
use gpui::{App, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, px};
use gpui_component::table::{Column, ColumnSort, TableDelegate, TableState};

use crate::theme::{EDITOR_FG, SYN_NUMBER, TEXT_MUTED, TEXT_PRIMARY, c};

/// Callback invoked when the user clicks a sortable column header in a server-paged Table Data view.
pub type RemoteSortHandler = Arc<dyn Fn(String, ColumnSort, &mut Window, &mut App) + 'static>;

/// Backing delegate for `gpui-component`'s virtual-scrolling `DataTable`.
pub struct SqlResultTableDelegate {
    columns: Vec<Column>,
    col_types: Vec<String>,
    rows: Vec<Vec<Option<String>>>,
    row_offset: usize,
    remote_sort: Option<RemoteSortHandler>,
}

impl SqlResultTableDelegate {
    pub fn empty() -> Self {
        Self {
            columns: Vec::new(),
            col_types: Vec::new(),
            rows: Vec::new(),
            row_offset: 0,
            remote_sort: None,
        }
    }

    pub fn from_result(
        result: &QueryResult,
        row_offset: usize,
        remote_sort: Option<RemoteSortHandler>,
    ) -> Self {
        let mut columns = Vec::with_capacity(result.columns.len() + 1);
        let mut col_types = Vec::with_capacity(result.columns.len() + 1);

        // Fixed left row-number column (#)
        columns.push(
            Column::new("#", "#")
                .width(px(52.0))
                .min_width(px(40.0))
                .max_width(px(90.0))
                .resizable(true)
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
            let header_chars = col.name.chars().count().max(col.type_name.chars().count());
            let chars = header_chars.max(max_sample_chars).clamp(8, 42);
            let width_px = (chars as f32 * 8.2 + 28.0).clamp(96.0, 340.0);

            columns.push(
                Column::new(SharedString::from(col.name.clone()), SharedString::from(col.name.clone()))
                    .width(px(width_px))
                    .min_width(px(72.0))
                    .max_width(px(640.0))
                    .sortable(),
            );
            col_types.push(col.type_name.clone());
        }

        Self {
            columns,
            col_types,
            rows: result.rows.clone(),
            row_offset,
            remote_sort,
        }
    }

    pub fn cell_text(&self, row_ix: usize, col_ix: usize) -> Option<String> {
        if col_ix == 0 {
            return Some((self.row_offset + row_ix + 1).to_string());
        }
        self.rows
            .get(row_ix)
            .and_then(|r| r.get(col_ix - 1))
            .map(|c| c.clone().unwrap_or_else(|| "NULL".to_owned()))
    }

    pub fn row_tsv(&self, row_ix: usize) -> Option<String> {
        let row = self.rows.get(row_ix)?;
        Some(
            row.iter()
                .map(|c| c.as_deref().unwrap_or("NULL"))
                .collect::<Vec<_>>()
                .join("\t"),
        )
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
            ColumnSort::Ascending => {
                self.rows
                    .sort_by(|a, b| compare_sql_cells(a.get(data_col), b.get(data_col)));
            }
            ColumnSort::Descending => {
                self.rows
                    .sort_by(|a, b| compare_sql_cells(b.get(data_col), a.get(data_col)));
            }
            ColumnSort::Default => {}
        }
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let name = self
            .columns
            .get(col_ix)
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let type_name = self.col_types.get(col_ix).cloned().unwrap_or_default();

        div()
            .w_full()
            .flex()
            .items_center()
            .gap_1p5()
            .overflow_hidden()
            .child(
                div()
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(if col_ix == 0 {
                        c(TEXT_MUTED)
                    } else {
                        c(TEXT_PRIMARY)
                    })
                    .truncate()
                    .child(name),
            )
            .child(if type_name.is_empty() {
                div().into_any_element()
            } else {
                div()
                    .text_size(crate::theme::text_micro())
                    .text_color(c(TEXT_MUTED))
                    .truncate()
                    .child(type_name)
                    .into_any_element()
            })
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if col_ix == 0 {
            return div()
                .w_full()
                .text_size(crate::theme::text_caption())
                .text_color(c(TEXT_MUTED))
                .child(format!("{}", self.row_offset + row_ix + 1))
                .into_any_element();
        }

        let cell = self.rows.get(row_ix).and_then(|r| r.get(col_ix - 1));
        match cell {
            Some(Some(val)) => {
                // Skip float parsing on long text/JSON blobs; no valid numeric cell exceeds 64 bytes.
                let is_numeric =
                    !val.is_empty() && val.len() <= 64 && val.parse::<f64>().is_ok();
                let preview = format_sql_cell_preview(val, 256);
                div()
                    .w_full()
                    .text_size(crate::theme::text_caption())
                    .text_color(if is_numeric {
                        c(SYN_NUMBER)
                    } else {
                        c(EDITOR_FG)
                    })
                    .truncate()
                    .child(preview)
                    .into_any_element()
            }
            _ => div()
                .w_full()
                .text_size(crate::theme::text_caption())
                .italic()
                .text_color(c(TEXT_MUTED))
                .child("NULL")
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

fn compare_sql_cells(a: Option<&Option<String>>, b: Option<&Option<String>>) -> Ordering {
    let a = a.and_then(|v| v.as_deref());
    let b = b.and_then(|v| v.as_deref());
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (Some(x), Some(y)) => match (x.parse::<f64>(), y.parse::<f64>()) {
            (Ok(nx), Ok(ny)) => nx.partial_cmp(&ny).unwrap_or_else(|| x.cmp(y)),
            _ => x.cmp(y),
        },
    }
}
