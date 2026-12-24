//! SQL write/destructive statement risk classification for production safety guards.

/// Risk classification of a single SQL statement before execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlRisk {
    /// Read-only query or benign session/introspection command (`SELECT`, `SHOW`, `EXPLAIN`, `DESCRIBE`, `USE`, `WITH ... SELECT`).
    Safe,
    /// `INSERT`, or `UPDATE` / `DELETE` that includes a `WHERE` clause.
    WriteWithCondition,
    /// `UPDATE` or `DELETE` without any top-level `WHERE` clause (high risk of full-table modification).
    WriteWithoutWhere,
    /// Destructive DDL (`DROP`, `TRUNCATE`, `ALTER`).
    DestructiveDdl,
}

impl SqlRisk {
    pub fn is_mutating(self) -> bool {
        !matches!(self, Self::Safe)
    }

    pub fn summary_zh(self) -> &'static str {
        match self {
            Self::Safe => "只读查询",
            Self::WriteWithCondition => "数据写入/变更语句",
            Self::WriteWithoutWhere => "高危操作：UPDATE / DELETE 缺少 WHERE 条件，可能影响整张表！",
            Self::DestructiveDdl => "高危 DDL 操作（DROP / TRUNCATE / ALTER）",
        }
    }
}

/// Classifies a single SQL statement by stripping leading comments/literals and inspecting
/// its top-level (paren-depth 0) keywords without false positives inside strings, comments, or CTEs.
pub fn classify_sql_risk(sql: &str) -> SqlRisk {
    let tokens = tokenize_top_level_keywords(sql);
    let Some(first) = tokens.first().map(String::as_str) else {
        return SqlRisk::Safe;
    };

    // CTE (`WITH ...`) may terminate in SELECT, INSERT, UPDATE, or DELETE at paren depth 0.
    let head = if first == "WITH" {
        tokens
            .iter()
            .skip(1)
            .map(String::as_str)
            .find(|t| matches!(*t, "SELECT" | "INSERT" | "UPDATE" | "DELETE" | "MERGE"))
            .unwrap_or("SELECT")
    } else {
        first
    };

    match head {
        "SELECT" | "SHOW" | "EXPLAIN" | "DESCRIBE" | "DESC" | "USE" | "PRAGMA" | "VALUES"
        | "TABLE" | "SET" => SqlRisk::Safe,
        "DROP" | "TRUNCATE" | "ALTER" | "RENAME" => SqlRisk::DestructiveDdl,
        "UPDATE" | "DELETE" => {
            if tokens.iter().any(|t| t == "WHERE") {
                SqlRisk::WriteWithCondition
            } else {
                SqlRisk::WriteWithoutWhere
            }
        }
        "INSERT" | "REPLACE" | "MERGE" | "UPSERT" | "CREATE" | "GRANT" | "REVOKE" => {
            SqlRisk::WriteWithCondition
        }
        _ => SqlRisk::Safe,
    }
}

/// Extracts uppercase ASCII identifier/keyword tokens at parenthesis depth 0 outside quotes
/// and `--`, `#`, `/* ... */` comments.
fn tokenize_top_level_keywords(sql: &str) -> Vec<String> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut depth = 0usize;
    let mut out = Vec::new();

    while i < len {
        let b = bytes[i];
        // Line comment `--` or `#`
        if (b == b'-' && i + 1 < len && bytes[i + 1] == b'-') || b == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment `/* ... */`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // Quoted strings / identifiers
        if matches!(b, b'\'' | b'"' | b'`') {
            let quote = b;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && quote != b'`' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    if i < len && bytes[i] == quote {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            continue;
        }
        if b == b'(' {
            depth += 1;
            i += 1;
            continue;
        }
        if b == b')' {
            depth = depth.saturating_sub(1);
            i += 1;
            continue;
        }
        // ASCII word token at depth 0
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if depth == 0 {
                out.push(sql[start..i].to_ascii_uppercase());
            }
            continue;
        }
        i += 1;
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_safe_write_unconditional_and_ddl_sql() {
        assert_eq!(classify_sql_risk("-- delete comment\nSELECT * FROM users"), SqlRisk::Safe);
        assert_eq!(classify_sql_risk("SHOW TABLES"), SqlRisk::Safe);
        assert_eq!(
            classify_sql_risk("UPDATE users SET name = 'a' WHERE id = 1"),
            SqlRisk::WriteWithCondition
        );
        assert_eq!(
            classify_sql_risk("DELETE FROM users -- WHERE id = 1"),
            SqlRisk::WriteWithoutWhere
        );
        assert_eq!(
            classify_sql_risk("UPDATE users SET note = 'WHERE id=1'"),
            SqlRisk::WriteWithoutWhere
        );
        assert_eq!(
            classify_sql_risk("/* prod */ TRUNCATE TABLE orders"),
            SqlRisk::DestructiveDdl
        );
        assert_eq!(
            classify_sql_risk("DROP TABLE IF EXISTS tmp_logs"),
            SqlRisk::DestructiveDdl
        );
        assert_eq!(
            classify_sql_risk("WITH cte AS (SELECT 1) DELETE FROM items"),
            SqlRisk::WriteWithoutWhere
        );
    }
}
