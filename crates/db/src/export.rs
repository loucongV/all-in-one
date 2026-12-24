//! Exporting `QueryResult` rows to CSV, JSON, and SQL INSERT formats.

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

/// Formats a `QueryResult` as a pretty-printed JSON array of row objects.
pub fn to_json(result: &QueryResult) -> String {
    let rows: Vec<serde_json::Map<String, serde_json::Value>> = result
        .rows
        .iter()
        .map(|row| {
            let mut obj = serde_json::Map::with_capacity(result.columns.len());
            for (idx, col) in result.columns.iter().enumerate() {
                let val = match row.get(idx).and_then(|c| c.as_deref()) {
                    Some(text) => serde_json::Value::String(text.to_owned()),
                    None => serde_json::Value::Null,
                };
                obj.insert(col.name.clone(), val);
            }
            obj
        })
        .collect();
    serde_json::to_string_pretty(&rows).unwrap_or_else(|_| "[]".to_owned())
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
            match cell {
                None => out.push_str("NULL"),
                Some(v) => {
                    out.push('\'');
                    out.push_str(&v.replace('\'', "''"));
                    out.push('\'');
                }
            }
        }
        out.push_str(");\n");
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
    fn exports_csv_json_and_sql_inserts() {
        let r = sample_result();
        let csv = to_csv(&r);
        assert_eq!(csv, "id,name\n1,\"Alice, \"\"A\"\"\"\n2,\n");

        let json = to_json(&r);
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed[0]["id"], "1");
        assert_eq!(parsed[1]["name"], serde_json::Value::Null);

        let sql = to_sql_inserts("users", &r);
        assert!(sql.contains("INSERT INTO users (id, name) VALUES ('1', 'Alice, \"A\"');"));
        assert!(sql.contains("INSERT INTO users (id, name) VALUES ('2', NULL);"));
    }
}
