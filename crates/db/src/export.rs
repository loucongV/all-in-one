//! Exporting `QueryResult` rows to SQL (INSERT / UPDATE / WHERE) and text/structured
//! formats (TSV / CSV / JSON / Markdown) for DataGrip-style Data Extractors.

use ide_db::QueryResult;

/// Formats a `QueryResult` as RFC-4180 CSV with a header row.
pub fn to_csv(result: &QueryResult) -> String {
    let mut out = String::new();
    for (idx, col) in result.columns.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        push_csv_field(&mut out, &col.name);
    }
    out.push('\n');

    for row in &result.rows {
        for (idx, cell) in row.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            if let Some(val) = cell {
                push_csv_field(&mut out, val);
            }
        }
        out.push('\n');
    }
    out
}

/// Formats a `QueryResult` as tab-separated values (TSV) suitable for pasting into spreadsheets
/// or documents. Embedded tabs and line breaks are flattened to spaces.
pub fn to_tsv(result: &QueryResult) -> String {
    if result.rows.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for (r_idx, row) in result.rows.iter().enumerate() {
        if r_idx > 0 {
            out.push('\n');
        }
        for (c_idx, cell) in row.iter().enumerate() {
            if c_idx > 0 {
                out.push('\t');
            }
            if let Some(val) = cell {
                for ch in val.chars() {
                    match ch {
                        '\t' | '\n' | '\r' => out.push(' '),
                        other => out.push(other),
                    }
                }
            }
        }
    }
    out
}

fn push_csv_field(out: &mut String, field: &str) {
    if field.contains([',', '"', '\n', '\r']) {
        out.push('"');
        for ch in field.chars() {
            if ch == '"' {
                out.push('"');
            }
            out.push(ch);
        }
        out.push('"');
    } else {
        out.push_str(field);
    }
}

/// Formats a `QueryResult` as a pretty-printed JSON array of row objects without
/// cloning column names or cell strings into an intermediate `serde_json::Value` tree.
pub fn to_json(result: &QueryResult) -> String {
    use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};

    struct RowRef<'a> {
        columns: &'a [ide_db::ResultColumn],
        row: &'a [Option<String>],
    }

    impl Serialize for RowRef<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut map = serializer.serialize_map(Some(self.columns.len()))?;
            for (idx, col) in self.columns.iter().enumerate() {
                let val = self.row.get(idx).and_then(|c| c.as_deref());
                map.serialize_entry(&col.name, &val)?;
            }
            map.end()
        }
    }

    struct RowsRef<'a>(&'a QueryResult);

    impl Serialize for RowsRef<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut seq = serializer.serialize_seq(Some(self.0.rows.len()))?;
            for row in &self.0.rows {
                seq.serialize_element(&RowRef {
                    columns: &self.0.columns,
                    row,
                })?;
            }
            seq.end()
        }
    }

    serde_json::to_string_pretty(&RowsRef(result)).unwrap_or_else(|_| "[]".to_owned())
}

fn push_sql_literal(out: &mut String, cell: Option<&str>) {
    match cell {
        None => out.push_str("NULL"),
        Some(v) => {
            out.push('\'');
            for ch in v.chars() {
                if ch == '\'' {
                    out.push('\'');
                }
                out.push(ch);
            }
            out.push('\'');
        }
    }
}

fn push_sql_predicate(out: &mut String, col: &str, cell: Option<&str>) {
    out.push_str(col);
    match cell {
        None => out.push_str(" IS NULL"),
        Some(_) => {
            out.push_str(" = ");
            push_sql_literal(out, cell);
        }
    }
}

/// Formats a `QueryResult` as SQL `INSERT INTO <table> (...) VALUES (...);` statements.
pub fn to_sql_inserts(table_name: &str, result: &QueryResult) -> String {
    if result.columns.is_empty() || result.rows.is_empty() {
        return String::new();
    }
    let table = if table_name.trim().is_empty() {
        "result_table"
    } else {
        table_name.trim()
    };
    let cols = result
        .columns
        .iter()
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");

    let mut out = String::new();
    for row in &result.rows {
        out.push_str("INSERT INTO ");
        out.push_str(table);
        out.push_str(" (");
        out.push_str(&cols);
        out.push_str(") VALUES (");
        for (idx, cell) in row.iter().enumerate() {
            if idx > 0 {
                out.push_str(", ");
            }
            push_sql_literal(&mut out, cell.as_deref());
        }
        out.push_str(");\n");
    }
    out
}

/// Formats a `QueryResult` as SQL `UPDATE <table> SET ... WHERE <col0> = ...;` statements.
pub fn to_sql_updates(table_name: &str, result: &QueryResult) -> String {
    if result.columns.is_empty() || result.rows.is_empty() {
        return String::new();
    }
    let table = if table_name.trim().is_empty() {
        "result_table"
    } else {
        table_name.trim()
    };
    let mut out = String::new();
    let set_start = if result.columns.len() > 1 { 1 } else { 0 };
    for row in &result.rows {
        out.push_str("UPDATE ");
        out.push_str(table);
        out.push_str(" SET ");
        for (offset, col) in result.columns[set_start..].iter().enumerate() {
            if offset > 0 {
                out.push_str(", ");
            }
            out.push_str(&col.name);
            out.push_str(" = ");
            push_sql_literal(
                &mut out,
                row.get(set_start + offset).and_then(|c| c.as_deref()),
            );
        }
        out.push_str(" WHERE ");
        push_sql_predicate(
            &mut out,
            &result.columns[0].name,
            row.first().and_then(|c| c.as_deref()),
        );
        out.push_str(";\n");
    }
    out
}

/// Formats a `QueryResult` as a SQL `WHERE` clause predicate matching the extracted rows.
pub fn to_where_clause(result: &QueryResult) -> String {
    if result.columns.is_empty() || result.rows.is_empty() {
        return String::new();
    }
    if result.columns.len() == 1 {
        let col = &result.columns[0].name;
        let mut non_nulls = Vec::new();
        let mut has_null = false;
        for row in &result.rows {
            match row.first().and_then(|c| c.as_deref()) {
                Some(v) => non_nulls.push(v),
                None => has_null = true,
            }
        }
        let mut parts = Vec::new();
        if !non_nulls.is_empty() {
            let mut in_expr = format!("{col} IN (");
            for (idx, val) in non_nulls.iter().enumerate() {
                if idx > 0 {
                    in_expr.push_str(", ");
                }
                push_sql_literal(&mut in_expr, Some(val));
            }
            in_expr.push(')');
            parts.push(in_expr);
        }
        if has_null {
            parts.push(format!("{col} IS NULL"));
        }
        return parts.join(" OR ");
    }

    let mut out = String::new();
    for (r_idx, row) in result.rows.iter().enumerate() {
        if r_idx > 0 {
            out.push_str("\nOR ");
        }
        out.push('(');
        for (c_idx, col) in result.columns.iter().enumerate() {
            if c_idx > 0 {
                out.push_str(" AND ");
            }
            push_sql_predicate(&mut out, &col.name, row.get(c_idx).and_then(|c| c.as_deref()));
        }
        out.push(')');
    }
    out
}

fn push_md_escaped(out: &mut String, s: &str) {
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '|' => out.push_str("\\|"),
            '\r' => {
                if chars.as_str().starts_with('\n') {
                    let _ = chars.next();
                }
                out.push_str("<br>");
            }
            '\n' => out.push_str("<br>"),
            other => out.push(other),
        }
    }
}

/// Formats a `QueryResult` as a GitHub-Flavored Markdown table.
pub fn to_markdown(result: &QueryResult) -> String {
    if result.columns.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(result.rows.len().saturating_mul(result.columns.len()) * 16);
    out.push('|');
    for col in &result.columns {
        out.push(' ');
        push_md_escaped(&mut out, &col.name);
        out.push_str(" |");
    }
    out.push('\n');
    out.push('|');
    for _ in &result.columns {
        out.push_str(" --- |");
    }
    out.push('\n');
    for row in &result.rows {
        out.push('|');
        for idx in 0..result.columns.len() {
            out.push(' ');
            match row.get(idx).and_then(|c| c.as_deref()) {
                Some(v) => push_md_escaped(&mut out, v),
                None => out.push_str("NULL"),
            }
            out.push_str(" |");
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ide_db::ResultColumn;

    fn sample_result() -> QueryResult {
        QueryResult {
            statement: "SELECT id, name FROM users".into(),
            columns: vec![
                ResultColumn {
                    name: "id".into(),
                    type_name: "INT".into(),
                },
                ResultColumn {
                    name: "name".into(),
                    type_name: "TEXT".into(),
                },
            ],
            rows: vec![
                vec![Some("1".into()), Some("Alice, \"A\"".into())],
                vec![Some("2".into()), None],
            ],
            affected: None,
            has_more: false,
            elapsed_ms: 1.0,
            execution_ms: 0.5,
            truncated: Vec::new(),
        }
    }

    #[test]
    fn exports_csv_tsv_json_sql_and_markdown() {
        let r = sample_result();
        let csv = to_csv(&r);
        assert_eq!(csv, "id,name\n1,\"Alice, \"\"A\"\"\"\n2,\n");

        let tsv = to_tsv(&r);
        assert_eq!(tsv, "1\tAlice, \"A\"\n2\t");

        let json = to_json(&r);
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed[0]["id"], "1");
        assert_eq!(parsed[1]["name"], serde_json::Value::Null);

        let sql = to_sql_inserts("users", &r);
        assert!(sql.contains("INSERT INTO users (id, name) VALUES ('1', 'Alice, \"A\"');"));
        assert!(sql.contains("INSERT INTO users (id, name) VALUES ('2', NULL);"));

        let upd = to_sql_updates("users", &r);
        assert!(upd.contains("UPDATE users SET name = 'Alice, \"A\"' WHERE id = '1';"));
        assert!(upd.contains("UPDATE users SET name = NULL WHERE id = '2';"));

        let where_sql = to_where_clause(&r);
        assert_eq!(
            where_sql,
            "(id = '1' AND name = 'Alice, \"A\"')\nOR (id = '2' AND name IS NULL)"
        );

        let md = to_markdown(&r);
        assert!(md.contains("| id | name |"));
        assert!(md.contains("| 2 | NULL |"));
    }
}
