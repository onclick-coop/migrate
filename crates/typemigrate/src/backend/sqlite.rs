//! The SQLite backend (rusqlite, bundled). Several Postgres mechanisms are
//! unnecessary rather than missing here:
//!
//! - No cursors, no `COPY`: SQLite is in-process — keyset-paginated SELECTs
//!   and cached prepared INSERTs inside the step transaction are already
//!   streaming and already fast (the 28x COPY win was network round trips).
//! - No advisory lock: immediate transactions serialize writers; SQLite is
//!   single-writer by nature.
//! - No FK detach/re-attach: SQLite cannot ALTER constraints at all. The
//!   idiom is the pragma pair — `foreign_keys=OFF` on the runner's
//!   connection (per-connection, so the app is unaffected), swap freely,
//!   then `PRAGMA foreign_key_check` before commit so a swap that broke
//!   referential integrity fails the step. Enforcement for the APP is also
//!   per-connection: application connections must `PRAGMA foreign_keys=ON`
//!   (SQLite ships it off).
//!
//! Tables are created `STRICT` (SQLite 3.37+): without it, type affinity
//! makes every column declaration advisory, which would hollow out the
//! schema the version structs promise.
//!
//! Scans are keyset-paginated (rowid, or `(key, rowid)` row-value
//! comparisons for ordered merge-join scans) instead of holding an open
//! statement across chunks — rusqlite rows borrow their statement, so
//! stateless-between-chunks is the shape that fits, and the step
//! transaction makes re-issued SELECTs read one consistent snapshot. NULL
//! keys order first (SQLite default, matching `Option`'s `Ord`) and are
//! walked as a separate phase, because row-value comparison against NULL
//! never matches.

use rusqlite::types::Value;

use super::{Arg, Backend, FETCH_CHUNK, ScanKey};
use crate::edge::{MigrationEdge, RunFn};
use crate::error::MigrateError;
use crate::row::{FromColumn, ToColumn, ToRow};
use crate::table::{ColumnDefault, Schema, SqlKind, SqlValue};

pub struct Sqlite;

/// Collects one row's values as wire-format params for a prepared INSERT.
#[derive(Default)]
pub struct SqliteRowWriter<'s>(pub Vec<&'s dyn rusqlite::types::ToSql>);

/// ONE blanket per backend over its native decode trait (see the Postgres
/// twin for the coherence reasoning).
impl<T: rusqlite::types::FromSql> FromColumn<Sqlite> for T {
    fn from_column(row: &rusqlite::Row<'_>, name: &str) -> Result<Self, MigrateError> {
        row.get(name).map_err(MigrateError::from)
    }
}

impl<T: rusqlite::types::ToSql> ToColumn<Sqlite> for T {
    fn to_column<'s>(&'s self, writer: &mut SqliteRowWriter<'s>) -> Result<(), MigrateError> {
        writer.0.push(self);
        Ok(())
    }
}

/// Canonical `$n` placeholders -> SQLite's `?n`.
fn rewrite_placeholders(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '$' && chars.peek().is_some_and(|d| d.is_ascii_digit()) {
            out.push('?');
        } else {
            out.push(c);
        }
    }
    out
}

fn params<'a>(args: &'a [Arg<'_>]) -> Vec<&'a dyn rusqlite::types::ToSql> {
    args.iter()
        .map(|arg| match arg {
            Arg::Str(s) => s as &dyn rusqlite::types::ToSql,
            Arg::I64(i) => i as &dyn rusqlite::types::ToSql,
        })
        .collect()
}

pub(crate) fn sqlite_type(kind: SqlKind) -> &'static str {
    match kind {
        SqlKind::Boolean | SqlKind::Integer | SqlKind::BigInt => "INTEGER",
        SqlKind::DoublePrecision => "REAL",
        SqlKind::Text | SqlKind::TimestampTz | SqlKind::Jsonb => "TEXT",
    }
}

/// SQLite rendering of a declared default. Booleans are INTEGER 0/1 under
/// STRICT; expression defaults need parentheses.
pub(crate) fn default_sql(default: ColumnDefault) -> String {
    match default {
        ColumnDefault::Value(SqlValue::Int(i)) => i.to_string(),
        ColumnDefault::Value(SqlValue::Float(f)) => f.to_string(),
        ColumnDefault::Value(SqlValue::Text(s)) => format!("'{}'", s.replace('\'', "''")),
        ColumnDefault::Value(SqlValue::Bool(b)) => if b { "1" } else { "0" }.to_string(),
        ColumnDefault::Now => "(datetime('now'))".to_string(),
        ColumnDefault::Raw(sql) => format!("({sql})"),
    }
}

/// Keyset scan state. Unkeyed scans walk rowid; single-column keyed scans
/// walk NULL keys first (by rowid), then `(key, rowid)`; composite keys
/// (non-null by construction) keyset in a single phase over
/// `(k1, .., kn, rowid)`. Keys are held as dynamic [`Value`]s — the backend
/// needs no knowledge of the Rust key types.
pub struct SqliteScan {
    table: String,
    keys: Vec<String>,
    state: ScanState,
}

enum ScanState {
    Rowid { last: Option<i64> },
    NullKeys { last: Option<i64> },
    Keyed { last: Option<(Value, i64)> },
    Multi { last: Option<(Vec<Value>, i64)> },
    Done,
}

impl Backend for Sqlite {
    type Conn = rusqlite::Connection;
    type Cx<'cx> = rusqlite::Transaction<'cx>;
    type Row<'a> = rusqlite::Row<'a>;
    type RowWriter<'s> = SqliteRowWriter<'s>;
    type Scan = SqliteScan;
    type FkState = ();

    fn prepare_conn(conn: &mut Self::Conn) -> Result<(), MigrateError> {
        // foreign_keys is a no-op inside a transaction — set it here, before
        // any step begins. Per-connection: the app's connections keep their
        // own setting.
        conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        Ok(())
    }

    fn lock(_conn: &mut Self::Conn) -> Result<(), MigrateError> {
        Ok(())
    }

    fn unlock(_conn: &mut Self::Conn) -> Result<(), MigrateError> {
        Ok(())
    }

    fn begin(conn: &mut Self::Conn) -> Result<Self::Cx<'_>, MigrateError> {
        // Immediate: take the write lock now, so concurrent writers queue
        // behind busy_timeout instead of failing mid-step.
        Ok(conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?)
    }

    fn commit(cx: Self::Cx<'_>) -> Result<(), MigrateError> {
        Ok(cx.commit()?)
    }

    fn conn_batch(conn: &mut Self::Conn, sql: &str) -> Result<(), MigrateError> {
        Ok(conn.execute_batch(&format!("{sql};"))?)
    }

    fn conn_query_each(
        conn: &mut Self::Conn,
        sql: &str,
        args: &[Arg<'_>],
        f: &mut dyn FnMut(&Self::Row<'_>) -> Result<(), MigrateError>,
    ) -> Result<(), MigrateError> {
        let mut stmt = conn.prepare(&rewrite_placeholders(sql))?;
        let mut rows = stmt.query(&params(args)[..])?;
        while let Some(row) = rows.next()? {
            f(row)?;
        }
        Ok(())
    }

    fn execute(cx: &mut Self::Cx<'_>, sql: &str, args: &[Arg<'_>]) -> Result<(), MigrateError> {
        cx.execute(&rewrite_placeholders(sql), &params(args)[..])?;
        Ok(())
    }

    fn write_chunk<T: ToRow<Self>>(
        cx: &mut Self::Cx<'_>,
        schema: &Schema,
        table: &str,
        rows: &[T],
    ) -> Result<(), MigrateError> {
        if rows.is_empty() {
            return Ok(());
        }
        let columns = schema
            .columns
            .iter()
            .map(|c| format!("\"{}\"", c.name))
            .collect::<Vec<_>>()
            .join(", ");
        let placeholders = (1..=schema.columns.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut stmt = cx.prepare_cached(&format!(
            "INSERT INTO \"{table}\" ({columns}) VALUES ({placeholders})"
        ))?;
        for row in rows {
            let mut values = SqliteRowWriter::default();
            row.bind_row(&mut values)?;
            stmt.execute(&values.0[..])?;
        }
        Ok(())
    }

    fn open_scan(
        _cx: &mut Self::Cx<'_>,
        table: &str,
        key: Option<&ScanKey>,
        _tag: &str,
    ) -> Result<Self::Scan, MigrateError> {
        Ok(SqliteScan {
            table: table.to_string(),
            keys: key
                .map(|k| k.columns.iter().map(|(n, _)| n.to_string()).collect())
                .unwrap_or_default(),
            state: match key {
                None => ScanState::Rowid { last: None },
                Some(k) if k.columns.len() == 1 => ScanState::NullKeys { last: None },
                Some(_) => ScanState::Multi { last: None },
            },
        })
    }

    fn scan_chunk(
        cx: &mut Self::Cx<'_>,
        scan: &mut Self::Scan,
        f: &mut dyn FnMut(&Self::Row<'_>) -> Result<(), MigrateError>,
    ) -> Result<usize, MigrateError> {
        // Phases may come up empty without the scan being exhausted; loop
        // until at least one row is delivered or the scan is truly done.
        loop {
            let key = scan.keys.first().cloned().unwrap_or_default();
            let (sql, binds): (String, Vec<Value>) = match &scan.state {
                ScanState::Done => return Ok(0),
                ScanState::Rowid { last } => {
                    let cond = match last {
                        Some(r) => format!("WHERE rowid > {r} "),
                        None => String::new(),
                    };
                    (
                        format!(
                            "SELECT rowid AS __tm_rowid, * FROM \"{}\" {cond}\
                             ORDER BY rowid LIMIT {FETCH_CHUNK}",
                            scan.table
                        ),
                        vec![],
                    )
                }
                ScanState::NullKeys { last } => {
                    let cond = match last {
                        Some(r) => format!("AND rowid > {r} "),
                        None => String::new(),
                    };
                    (
                        format!(
                            "SELECT rowid AS __tm_rowid, * FROM \"{}\" \
                             WHERE \"{key}\" IS NULL {cond}\
                             ORDER BY rowid LIMIT {FETCH_CHUNK}",
                            scan.table
                        ),
                        vec![],
                    )
                }
                ScanState::Keyed { last } => match last {
                    Some((value, rowid)) => (
                        format!(
                            "SELECT rowid AS __tm_rowid, * FROM \"{}\" \
                             WHERE \"{key}\" IS NOT NULL AND (\"{key}\", rowid) > (?1, {rowid}) \
                             ORDER BY \"{key}\", rowid LIMIT {FETCH_CHUNK}",
                            scan.table
                        ),
                        vec![value.clone()],
                    ),
                    None => (
                        format!(
                            "SELECT rowid AS __tm_rowid, * FROM \"{}\" \
                             WHERE \"{key}\" IS NOT NULL \
                             ORDER BY \"{key}\", rowid LIMIT {FETCH_CHUNK}",
                            scan.table
                        ),
                        vec![],
                    ),
                },
                ScanState::Multi { last } => {
                    let cols = scan
                        .keys
                        .iter()
                        .map(|k| format!("\"{k}\""))
                        .collect::<Vec<_>>()
                        .join(", ");
                    match last {
                        Some((values, rowid)) => {
                            let marks = (1..=values.len())
                                .map(|i| format!("?{i}"))
                                .collect::<Vec<_>>()
                                .join(", ");
                            (
                                format!(
                                    "SELECT rowid AS __tm_rowid, * FROM \"{}\" \
                                     WHERE ({cols}, rowid) > ({marks}, {rowid}) \
                                     ORDER BY {cols}, rowid LIMIT {FETCH_CHUNK}",
                                    scan.table
                                ),
                                values.clone(),
                            )
                        }
                        None => (
                            format!(
                                "SELECT rowid AS __tm_rowid, * FROM \"{}\" \
                                 ORDER BY {cols}, rowid LIMIT {FETCH_CHUNK}",
                                scan.table
                            ),
                            vec![],
                        ),
                    }
                }
            };

            let mut stmt = cx.prepare(&sql)?;
            let bind_refs: Vec<&dyn rusqlite::types::ToSql> = binds
                .iter()
                .map(|v| v as &dyn rusqlite::types::ToSql)
                .collect();
            let mut rows = stmt.query(&bind_refs[..])?;
            let mut count = 0usize;
            let mut last_rowid = 0i64;
            let mut last_key: Option<Value> = None;
            let mut last_keys: Vec<Value> = Vec::new();
            while let Some(row) = rows.next()? {
                last_rowid = row.get("__tm_rowid")?;
                match &scan.state {
                    ScanState::Keyed { .. } => last_key = Some(row.get(key.as_str())?),
                    ScanState::Multi { .. } => {
                        last_keys = scan
                            .keys
                            .iter()
                            .map(|k| row.get(k.as_str()))
                            .collect::<Result<_, _>>()?;
                    }
                    _ => {}
                }
                f(row)?;
                count += 1;
            }
            drop(rows);
            drop(stmt);

            scan.state = match (&scan.state, count) {
                // A full chunk continues its phase; a short or empty one
                // moves on (rows can't appear behind the keyset inside one
                // transaction snapshot).
                (ScanState::Rowid { .. }, n) if n == FETCH_CHUNK => ScanState::Rowid {
                    last: Some(last_rowid),
                },
                (ScanState::Rowid { .. }, _) => ScanState::Done,
                (ScanState::NullKeys { .. }, n) if n == FETCH_CHUNK => ScanState::NullKeys {
                    last: Some(last_rowid),
                },
                (ScanState::NullKeys { .. }, _) => ScanState::Keyed { last: None },
                (ScanState::Keyed { .. }, n) if n == FETCH_CHUNK => ScanState::Keyed {
                    last: Some((last_key.expect("full chunk has a last key"), last_rowid)),
                },
                (ScanState::Keyed { .. }, _) => ScanState::Done,
                (ScanState::Multi { .. }, n) if n == FETCH_CHUNK => ScanState::Multi {
                    last: Some((last_keys, last_rowid)),
                },
                (ScanState::Multi { .. }, _) => ScanState::Done,
                (ScanState::Done, _) => ScanState::Done,
            };

            if count > 0 {
                return Ok(count);
            }
            if matches!(scan.state, ScanState::Done) {
                return Ok(0);
            }
        }
    }

    fn close_scan(_cx: &mut Self::Cx<'_>, _scan: Self::Scan) -> Result<(), MigrateError> {
        Ok(())
    }

    fn fk_prepare_swap(
        _cx: &mut Self::Cx<'_>,
        _tables: &[&str],
    ) -> Result<Self::FkState, MigrateError> {
        Ok(())
    }

    /// The whole-database FK check before the step commits: with enforcement
    /// off on this connection, this is what turns a swap that broke
    /// referential integrity into a rolled-back step instead of committed
    /// corruption.
    fn fk_finish_swap(
        cx: &mut Self::Cx<'_>,
        _state: Self::FkState,
        _renamed: &[&str],
        _dropped: &[&str],
    ) -> Result<(), MigrateError> {
        let mut stmt = cx.prepare("PRAGMA foreign_key_check")?;
        let mut rows = stmt.query([])?;
        if let Some(row) = rows.next()? {
            let child: String = row.get(0)?;
            let parent: String = row.get(2)?;
            return Err(MigrateError::new(format!(
                "foreign key violation after swap: rows in \"{child}\" reference missing rows \
                 in \"{parent}\" — the step is rolled back"
            )));
        }
        Ok(())
    }

    fn create_table_sql(schema: &Schema, name: Option<&str>, _step_shadows: &[&str]) -> String {
        // FK enforcement is off on this connection: clauses re-resolve by
        // name at the post-swap foreign_key_check, no mapping needed.
        create_table_sql(schema, name, &[])
    }

    fn log_ddl(prefix: &str) -> String {
        log_ddl(prefix)
    }

    fn frontier_ddl(prefix: &str) -> String {
        frontier_ddl(prefix)
    }

    fn insert_log_sql(prefix: &str) -> String {
        insert_log_sql(prefix)
    }

    fn edge_run(edge: &MigrationEdge) -> RunFn<Self> {
        edge.run_sqlite
    }
}

/// The SQLite *dialect*, shared by every backend that speaks it (native
/// SQLite here; D1 over HTTP). Rendering only — execution strategy stays
/// per-backend.
pub(crate) fn create_table_sql(
    schema: &Schema,
    name: Option<&str>,
    shadow_refs: &[&str],
) -> String {
    let name = name.unwrap_or(schema.table);
    let key_columns: Vec<&str> = schema
        .columns
        .iter()
        .filter(|c| c.primary_key)
        .map(|c| c.name)
        .collect();
    let mut columns = schema
        .columns
        .iter()
        .map(|c| {
            let mut def = format!("\"{}\" {}", c.name, sqlite_type(c.kind));
            if !c.nullable {
                def.push_str(" NOT NULL");
            }
            if c.primary_key && key_columns.len() == 1 {
                def.push_str(" PRIMARY KEY");
            }
            if c.unique {
                def.push_str(" UNIQUE");
            }
            if let Some(default) = c.default {
                def.push_str(" DEFAULT ");
                def.push_str(&default_sql(default));
            }
            if let Some((table, column)) = c.references {
                let target = if shadow_refs.contains(&table) {
                    crate::edge::shadow_name(table)
                } else {
                    table.to_string()
                };
                def.push_str(&format!(" REFERENCES \"{target}\"(\"{column}\")"));
            }
            def
        })
        .collect::<Vec<_>>();
    if key_columns.len() > 1 {
        columns.push(format!(
            "PRIMARY KEY ({})",
            key_columns
                .iter()
                .map(|c| format!("\"{c}\""))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let columns = columns.join(", ");
    format!("CREATE TABLE \"{name}\" ({columns}) STRICT")
}

pub(crate) fn log_ddl(prefix: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {prefix}_log (\n\
             \x20   seq        INTEGER PRIMARY KEY AUTOINCREMENT,\n\
             \x20   step_id    TEXT NOT NULL,\n\
             \x20   run_id     INTEGER NOT NULL,\n\
             \x20   direction  TEXT NOT NULL,\n\
             \x20   edges      TEXT NOT NULL,\n\
             \x20   code_hash  TEXT NOT NULL,\n\
             \x20   status     TEXT NOT NULL,\n\
             \x20   started_at TEXT,\n\
             \x20   finished_at TEXT\n\
             )"
    )
}

pub(crate) fn frontier_ddl(prefix: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {prefix}_frontier (\n\
         \x20   table_name TEXT PRIMARY KEY,\n\
         \x20   version    TEXT NOT NULL\n\
         )"
    )
}

pub(crate) fn insert_log_sql(prefix: &str) -> String {
    format!(
        "INSERT INTO {prefix}_log (step_id, run_id, direction, edges, code_hash, status, \
         started_at, finished_at) \
         VALUES ($1, $2, $3, $4, $5, 'applied', datetime('now'), datetime('now'))"
    )
}
