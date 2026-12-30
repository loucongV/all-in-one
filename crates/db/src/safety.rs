//! SQL write/destructive statement risk classification and strict read-only verification
//! for production safety guards and MCP database query enforcement.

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

const STRICT_FORBIDDEN_KEYWORDS_ANY_DEPTH: &[&str] = &[
    "INSERT",
    "UPDATE",
    "DELETE",
    "MERGE",
    "UPSERT",
    "REPLACE",
    "DROP",
    "ALTER",
    "CREATE",
    "TRUNCATE",
    "RENAME",
    "GRANT",
    "REVOKE",
    "CALL",
    "EXEC",
    "EXECUTE",
    "DO",
    "COPY",
    "LOAD",
    "ATTACH",
    "DETACH",
    "VACUUM",
    "FLUSH",
    "RESET",
    "KILL",
    "SHUTDOWN",
    "LOCK",
    "UNLOCK",
    "PREPARE",
    "DEALLOCATE",
    "SET",
    "OPTIMIZE",
    "SYSTEM",
    "BEGIN",
    "START",
    "COMMIT",
    "ROLLBACK",
    "SAVEPOINT",
    "REFRESH",
];

struct LexedSql {
    top_level: Vec<String>,
    all_depths: Vec<String>,
    has_mysql_executable_comment: bool,
    has_equals_at_top_level: bool,
}

/// Strictly verifies that a single SQL statement is read-only using a **default-deny allowlist**.
///
/// Defends against writable CTEs (`WITH d AS (DELETE ...) SELECT ...`), `SET` session tampering,
/// `PRAGMA writable_schema = ON`, `EXPLAIN ANALYZE <DML>`, `SELECT ... INTO`, MySQL versioned
/// executable comments (`/*!50000 ... */`), stored-procedure `CALL`/`EXEC`/`DO`, and `COPY`/`LOAD`.
pub fn is_strictly_read_only_sql(sql: &str) -> Result<(), &'static str> {
    let lexed = lex_sql_keywords(sql);
    if lexed.has_mysql_executable_comment {
        return Err("只读模式禁止包含 MySQL 可执行条件注释（/*! ... */）");
    }
    let Some(first) = lexed.top_level.first().map(String::as_str) else {
        return Err("只读模式拒绝空语句或顶层被括号包裹的语句");
    };

    if lexed
        .all_depths
        .iter()
        .any(|tok| STRICT_FORBIDDEN_KEYWORDS_ANY_DEPTH.contains(&tok.as_str()))
    {
        return Err("只读模式拦截到写入、DDL、过程调用或会话修改关键字");
    }

    match first {
        "SELECT" => {
            if lexed.top_level.iter().any(|t| t == "INTO") {
                return Err("只读模式禁止 SELECT ... INTO 输出或建表语句");
            }
            Ok(())
        }
        "WITH" => {
            if lexed.top_level.iter().any(|t| t == "INTO") {
                return Err("只读模式禁止 WITH ... SELECT INTO 语句");
            }
            let has_top_select = lexed
                .top_level
                .iter()
                .skip(1)
                .any(|t| matches!(t.as_str(), "SELECT" | "VALUES" | "TABLE"));
            if has_top_select {
                Ok(())
            } else {
                Err("只读模式仅允许以 SELECT / VALUES / TABLE 结尾的 WITH 查询")
            }
        }
        "SHOW" | "DESCRIBE" | "DESC" | "VALUES" | "TABLE" => Ok(()),
        "EXPLAIN" => {
            if lexed.all_depths.iter().any(|t| t == "ANALYZE") {
                return Err("只读模式禁止 EXPLAIN ANALYZE（可能实际执行语句）");
            }
            Ok(())
        }
        "PRAGMA" => {
            if lexed.has_equals_at_top_level {
                return Err("只读模式禁止带赋值的 PRAGMA 语句");
            }
            let allowed_pragma = lexed
                .top_level
                .get(1)
                .map(String::as_str)
                .is_some_and(|name| {
                    matches!(
                        name,
                        "TABLE_INFO"
                            | "TABLE_XINFO"
                            | "INDEX_LIST"
                            | "INDEX_INFO"
                            | "INDEX_XINFO"
                            | "FOREIGN_KEY_LIST"
                            | "DATABASE_LIST"
                            | "COMPILE_OPTIONS"
                            | "USER_VERSION"
                            | "SCHEMA_VERSION"
                    )
                });
            if allowed_pragma {
                Ok(())
            } else {
                Err("只读模式仅允许只读元信息 PRAGMA 查询")
            }
        }
        _ => Err("只读模式仅允许 SELECT / WITH / SHOW / DESCRIBE / EXPLAIN 等只读查询"),
    }
}

/// Classifies a single SQL statement for interactive console safety prompts.
pub fn classify_sql_risk(sql: &str) -> SqlRisk {
    let lexed = lex_sql_keywords(sql);
    if lexed.has_mysql_executable_comment {
        return SqlRisk::WriteWithCondition;
    }
    let Some(first) = lexed.top_level.first().map(String::as_str) else {
        // Parenthesized DML like `(DELETE FROM users)` has no depth-0 tokens; inspect inner tokens.
        return if lexed
            .all_depths
            .iter()
            .any(|t| matches!(t.as_str(), "DROP" | "TRUNCATE" | "ALTER" | "RENAME"))
        {
            SqlRisk::DestructiveDdl
        } else if lexed
            .all_depths
            .iter()
            .any(|t| STRICT_FORBIDDEN_KEYWORDS_ANY_DEPTH.contains(&t.as_str()))
        {
            SqlRisk::WriteWithCondition
        } else {
            SqlRisk::Safe
        };
    };

    // CTE (`WITH ...`) may contain writable CTE clauses inside parentheses or terminate in DML.
    let head = if first == "WITH" {
        if let Some(dml) = lexed.all_depths.iter().find(|t| {
            matches!(
                t.as_str(),
                "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "UPSERT" | "REPLACE"
            )
        }) {
            dml.as_str()
        } else {
            "SELECT"
        }
    } else {
        first
    };

    match head {
        "SELECT" | "SHOW" | "DESCRIBE" | "DESC" | "USE" | "VALUES" | "TABLE" => SqlRisk::Safe,
        "EXPLAIN" => {
            if lexed.all_depths.iter().any(|t| t == "ANALYZE")
                && lexed
                    .all_depths
                    .iter()
                    .any(|t| STRICT_FORBIDDEN_KEYWORDS_ANY_DEPTH.contains(&t.as_str()))
            {
                SqlRisk::WriteWithCondition
            } else {
                SqlRisk::Safe
            }
        }
        "PRAGMA" => {
            if lexed.has_equals_at_top_level {
                SqlRisk::WriteWithCondition
            } else {
                SqlRisk::Safe
            }
        }
        "DROP" | "TRUNCATE" | "ALTER" | "RENAME" => SqlRisk::DestructiveDdl,
        "UPDATE" | "DELETE" => {
            if lexed.top_level.iter().any(|t| t == "WHERE")
                || (first == "WITH" && lexed.all_depths.iter().any(|t| t == "WHERE"))
            {
                SqlRisk::WriteWithCondition
            } else {
                SqlRisk::WriteWithoutWhere
            }
        }
        "INSERT" | "REPLACE" | "MERGE" | "UPSERT" | "CREATE" | "GRANT" | "REVOKE" | "CALL"
        | "EXEC" | "EXECUTE" | "DO" | "COPY" | "LOAD" | "ATTACH" | "DETACH" | "VACUUM"
        | "FLUSH" | "RESET" | "KILL" | "SHUTDOWN" | "SET" => SqlRisk::WriteWithCondition,
        _ => SqlRisk::WriteWithCondition,
    }
}

/// Lexes uppercase ASCII identifier/keyword tokens outside quotes, dollar-quoted strings
/// (`$$...$$` / `$tag$...$tag$`), and `--` / `#` / `/* ... */` comments, tracking both
/// depth-0 and nested-paren tokens as well as MySQL executable comments (`/*!`).
fn lex_sql_keywords(sql: &str) -> LexedSql {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut depth = 0usize;
    let mut top_level = Vec::new();
    let mut all_depths = Vec::new();
    let mut has_mysql_executable_comment = false;
    let mut has_equals_at_top_level = false;

    while i < len {
        let b = bytes[i];
        // Line comment `--` or `#`
        if (b == b'-' && i + 1 < len && bytes[i + 1] == b'-') || b == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment `/* ... */` (flag MySQL versioned executable comments `/*! ... */`)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            if i + 2 < len && bytes[i + 2] == b'!' {
                has_mysql_executable_comment = true;
            }
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // PostgreSQL dollar-quoted string literal `$tag$ ... $tag$`
        if b == b'$' {
            let mut j = i + 1;
            while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j < len && bytes[j] == b'$' {
                let delim = &bytes[i..=j];
                i = j + 1;
                while i + delim.len() <= len {
                    if &bytes[i..i + delim.len()] == delim {
                        i += delim.len();
                        break;
                    }
                    i += 1;
                }
                continue;
            }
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
        if b == b'=' && depth == 0 {
            has_equals_at_top_level = true;
            i += 1;
            continue;
        }
        // ASCII word token
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let tok = sql[start..i].to_ascii_uppercase();
            if depth == 0 {
                top_level.push(tok.clone());
            }
            all_depths.push(tok);
            continue;
        }
        i += 1;
    }

    LexedSql {
        top_level,
        all_depths,
        has_mysql_executable_comment,
        has_equals_at_top_level,
    }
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
        assert_eq!(
            classify_sql_risk("WITH d AS (DELETE FROM users RETURNING *) SELECT * FROM d"),
            SqlRisk::WriteWithoutWhere
        );
    }

    #[test]
    fn strict_read_only_guard_allows_select_and_blocks_all_bypass_vectors() {
        for allowed in [
            "SELECT * FROM orders LIMIT 10",
            "-- comment\nWITH recent AS (SELECT id FROM orders) SELECT * FROM recent",
            "SHOW TABLES",
            "DESCRIBE users",
            "EXPLAIN SELECT * FROM users",
            "PRAGMA table_info(users)",
            "SELECT 'DELETE FROM users' AS sample",
            "SELECT $$DELETE FROM (users$$ AS pg_literal",
        ] {
            assert!(
                is_strictly_read_only_sql(allowed).is_ok(),
                "expected read-only query to be allowed: {allowed}"
            );
        }

        for blocked in [
            "WITH d AS (DELETE FROM users RETURNING *) SELECT * FROM d",
            "SET SESSION TRANSACTION READ WRITE",
            "SET default_transaction_read_only = off",
            "EXPLAIN ANALYZE DELETE FROM users",
            "PRAGMA writable_schema = ON",
            "PRAGMA query_only = OFF",
            "ATTACH DATABASE '/tmp/x.db' AS x",
            "CALL dangerous_proc()",
            "EXEC sp_executesql N'DROP TABLE x'",
            "DO $$ BEGIN DELETE FROM users; END $$",
            "COPY users TO PROGRAM 'id'",
            "LOAD DATA INFILE '/etc/passwd' INTO TABLE t",
            "SELECT * INTO OUTFILE '/tmp/x' FROM users",
            "/*!50000 DELETE FROM users */",
            "(DELETE FROM users)",
            "VACUUM INTO '/tmp/copy.db'",
        ] {
            assert!(
                is_strictly_read_only_sql(blocked).is_err(),
                "expected mutating/bypass query to be blocked: {blocked}"
            );
        }
    }
}
