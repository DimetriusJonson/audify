//! sqlx 0.9 restricts `query()`/`query_as()` to `&'static str` SQL. Every dynamic
//! string below is assembled exclusively from `const` fragments (column lists, table
//! names) defined in `models` and the repo modules — user input never reaches the SQL
//! text, all dynamic values are bind parameters. `safe()` is the single audited
//! escape hatch.

use sqlx::AssertSqlSafe;

/// Wraps an owned SQL string that is known-safe (built from constants only).
pub fn safe(sql: String) -> AssertSqlSafe<String> {
    AssertSqlSafe(sql)
}
