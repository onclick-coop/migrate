//! The Cloudflare D1 backend: the SQLite dialect over a synchronous HTTP
//! executor (the REST `/query` endpoint). Migrations are a deploy-time batch
//! job run from a real machine (CI, a dev box) — NOT from inside a Worker,
//! whose CPU/time caps are the wrong place for bulk data rewrites. That
//! keeps this backend sync and native, like the others.
//!
//! D1 has no interactive transactions (`BEGIN` is not supported), which
//! reshapes the executor around the crash model instead of breaking it:
//!
//! - **Shadow fills need no transaction.** Every write lands in a shadow
//!   table; a crash strands orphan shadows and touches nothing canonical.
//!   The runner drops-if-exists before creating shadows, so strands never
//!   block a restart.
//! - **The swap + ledger flush as ONE multi-statement request.** The REST
//!   endpoint executes semicolon-joined statements as a batch (the Workers
//!   `batch()` contract: sequential, aborted-and-rolled-back on failure).
//!   [`Backend::fk_prepare_swap`] — already the "swap begins" signal — flips
//!   the context into buffering; `commit` flushes. The flush opens with
//!   `PRAGMA defer_foreign_keys = on` (D1 supports it, scoped to the
//!   current transaction), so FK enforcement — which D1 cannot turn off —
//!   is deferred across the swap and re-checked at commit: a swap that
//!   broke referential integrity fails the batch.
//! - **FK clauses bind to table OBJECTS here** (enforcement can never be
//!   disabled, and `ALTER TABLE RENAME` rewrites referencing clauses to
//!   follow the renamed table — `legacy_alter_table` is ineffective inside
//!   a transaction). Used deliberately: shadow tables declare REFERENCES
//!   against the parent's SHADOW name, so nothing references the old
//!   parent (its drop is violation-free) and the parent's swap rename
//!   automatically rewrites children's clauses to the final name. The
//!   `defer_foreign_keys` bridge covers drop ordering (a fan-in drops the
//!   old parent before the consumed child; the deferred counter returns to
//!   zero when the child drops). Limitation: an FK from a table NOT part
//!   of the step to a table the step replaces fails the flush (safely —
//!   the batch rolls back); rewrite such children in the same step.
//! - **Reads are not snapshot-isolated** across chunked requests: quiesce
//!   the application during migration (deploy-time discipline). The run
//!   lock is a claim row in `_typemigrate_lock` (no advisory locks over
//!   HTTP); a crashed run leaves it held — clear with
//!   `DELETE FROM _typemigrate_lock`.
//!
//! Values are inlined as SQL literals rather than bound (the REST `params`
//! are strings, which STRICT integer columns would reject); escaping is
//! owned here, same as `ColumnDefault` rendering. Caveat: result rows
//! arrive as JSON, so integers beyond 2^53 lose precision over this
//! transport — avoid REST-migrating tables with such ids.

use serde_json::Value as Json;

use super::sqlite as dialect;
use super::{Arg, Backend, FETCH_CHUNK, ScanKey};
use crate::edge::{MigrationEdge, RunFn};
use crate::entity::{Entity, Id};
use crate::error::MigrateError;
use crate::row::{FromColumn, ToColumn, ToRow};
use crate::table::Schema;

/// Rows per INSERT statement in a chunk flush (a 1024-row chunk becomes ~20
/// statements in one request — statement size stays under D1's query caps).
const INSERT_ROWS_PER_STMT: usize = 50;

pub struct D1;

/// Connection handle: endpoint + bearer token. [`D1Client::new`] builds the
/// Cloudflare REST URL; [`D1Client::with_endpoint`] points anywhere that
/// speaks the `/query` protocol (a local test double, a proxy).
pub struct D1Client {
    agent: ureq::Agent,
    endpoint: String,
    token: String,
}

impl D1Client {
    pub fn new(account_id: &str, database_id: &str, api_token: impl Into<String>) -> Self {
        Self::with_endpoint(
            format!(
                "https://api.cloudflare.com/client/v4/accounts/{account_id}/d1/database/{database_id}/query"
            ),
            api_token,
        )
    }

    pub fn with_endpoint(endpoint: impl Into<String>, api_token: impl Into<String>) -> Self {
        Self {
            agent: ureq::Agent::new(),
            endpoint: endpoint.into(),
            token: api_token.into(),
        }
    }

    /// POST one request; return the per-statement `results` arrays.
    fn request(&self, sql: &str) -> Result<Vec<Json>, MigrateError> {
        let response = self
            .agent
            .post(&self.endpoint)
            .set("Authorization", &format!("Bearer {}", self.token))
            .send_json(serde_json::json!({ "sql": sql }))
            .map_err(|err| match err {
                ureq::Error::Status(code, resp) => {
                    let body = resp.into_string().unwrap_or_default();
                    MigrateError::new(format!("D1 request failed (HTTP {code}): {body}"))
                }
                other => MigrateError::new(format!("D1 request failed: {other}")),
            })?;
        let body: Json = response
            .into_json()
            .map_err(|e| MigrateError::new(format!("D1 response is not JSON: {e}")))?;
        if body["success"] != Json::Bool(true) {
            return Err(MigrateError::new(format!(
                "D1 query failed: {}",
                body["errors"]
            )));
        }
        match &body["result"] {
            Json::Array(results) => Ok(results.iter().map(|r| r["results"].clone()).collect()),
            _ => Ok(vec![]),
        }
    }
}

/// One decoded result row: column name -> JSON value.
pub type D1Row = serde_json::Map<String, Json>;

fn rows_of(results: Json) -> Result<Vec<D1Row>, MigrateError> {
    match results {
        Json::Array(rows) => rows
            .into_iter()
            .map(|row| match row {
                Json::Object(map) => Ok(map),
                other => Err(MigrateError::new(format!(
                    "D1 row is not an object: {other}"
                ))),
            })
            .collect(),
        Json::Null => Ok(vec![]),
        other => Err(MigrateError::new(format!(
            "D1 results is not an array: {other}"
        ))),
    }
}

// ----- value codecs: inline SQL literals out, JSON in -----

/// An owned wire value, rendered as a SQL literal (this backend never binds
/// parameters — see the module docs).
#[derive(Debug, Clone)]
pub enum D1Value {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
}

impl D1Value {
    fn literal(&self) -> String {
        match self {
            Self::Null => "NULL".to_string(),
            Self::Int(i) => i.to_string(),
            Self::Real(f) => f.to_string(),
            Self::Text(s) => format!("'{}'", s.replace('\'', "''")),
        }
    }

    fn from_json(value: &Json) -> Result<Self, MigrateError> {
        match value {
            Json::Null => Ok(Self::Null),
            Json::Bool(b) => Ok(Self::Int(i64::from(*b))),
            Json::Number(n) => match n.as_i64() {
                Some(i) => Ok(Self::Int(i)),
                None => Ok(Self::Real(n.as_f64().unwrap_or(f64::NAN))),
            },
            Json::String(s) => Ok(Self::Text(s.clone())),
            other => Err(MigrateError::new(format!("unsupported D1 value: {other}"))),
        }
    }
}

/// Encode one Rust value as a D1 wire value. This backend has no native
/// wire trait to blanket over (it IS the wire), so the trait is ours; `Id`
/// participates by delegation like any crate type.
pub trait IntoD1Value {
    fn d1_value(&self) -> D1Value;
}

/// Decode one Rust value from a D1 JSON cell.
pub trait FromD1Value: Sized {
    fn from_d1(value: &Json) -> Result<Self, MigrateError>;
}

macro_rules! d1_int {
    ($($ty:ty),+) => {$(
        impl IntoD1Value for $ty {
            fn d1_value(&self) -> D1Value {
                D1Value::Int(i64::from(*self))
            }
        }
        impl FromD1Value for $ty {
            fn from_d1(value: &Json) -> Result<Self, MigrateError> {
                value
                    .as_i64()
                    .and_then(|i| <$ty>::try_from(i).ok())
                    .ok_or_else(|| {
                        MigrateError::new(format!("expected integer, got {value}"))
                    })
            }
        }
    )+};
}
d1_int!(i64, i32);

impl IntoD1Value for f64 {
    fn d1_value(&self) -> D1Value {
        D1Value::Real(*self)
    }
}
impl FromD1Value for f64 {
    fn from_d1(value: &Json) -> Result<Self, MigrateError> {
        value
            .as_f64()
            .ok_or_else(|| MigrateError::new(format!("expected number, got {value}")))
    }
}

impl IntoD1Value for bool {
    fn d1_value(&self) -> D1Value {
        D1Value::Int(i64::from(*self))
    }
}
impl FromD1Value for bool {
    fn from_d1(value: &Json) -> Result<Self, MigrateError> {
        // Stored as INTEGER 0/1; tolerate JSON booleans too.
        match value {
            Json::Bool(b) => Ok(*b),
            _ => match value.as_i64() {
                Some(0) => Ok(false),
                Some(1) => Ok(true),
                _ => Err(MigrateError::new(format!("expected 0/1, got {value}"))),
            },
        }
    }
}

impl IntoD1Value for String {
    fn d1_value(&self) -> D1Value {
        D1Value::Text(self.clone())
    }
}
impl FromD1Value for String {
    fn from_d1(value: &Json) -> Result<Self, MigrateError> {
        value
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| MigrateError::new(format!("expected text, got {value}")))
    }
}

impl<T: IntoD1Value> IntoD1Value for Option<T> {
    fn d1_value(&self) -> D1Value {
        match self {
            Some(v) => v.d1_value(),
            None => D1Value::Null,
        }
    }
}
impl<T: FromD1Value> FromD1Value for Option<T> {
    fn from_d1(value: &Json) -> Result<Self, MigrateError> {
        match value {
            Json::Null => Ok(None),
            other => T::from_d1(other).map(Some),
        }
    }
}

impl<E: Entity> IntoD1Value for Id<E>
where
    E::Raw: IntoD1Value,
{
    fn d1_value(&self) -> D1Value {
        self.0.d1_value()
    }
}
impl<E: Entity> FromD1Value for Id<E>
where
    E::Raw: FromD1Value,
{
    fn from_d1(value: &Json) -> Result<Self, MigrateError> {
        E::Raw::from_d1(value).map(Id)
    }
}

/// Collects one row's values, owned (encoding renders literals, not binds).
#[derive(Default)]
pub struct D1RowWriter(pub Vec<D1Value>);

impl<T: IntoD1Value> ToColumn<D1> for T {
    fn to_column(&self, writer: &mut D1RowWriter) -> Result<(), MigrateError> {
        writer.0.push(self.d1_value());
        Ok(())
    }
}

impl<T: FromD1Value> FromColumn<D1> for T {
    fn from_column(row: &D1Row, name: &str) -> Result<Self, MigrateError> {
        let value = row
            .get(name)
            .ok_or_else(|| MigrateError::new(format!("column \"{name}\" missing in D1 row")))?;
        T::from_d1(value)
    }
}

// ----- execution context -----

/// In-step handle. There is no server-side transaction: statements execute
/// immediately (crash-safe by the shadow model) until [`Backend::
/// fk_prepare_swap`] flips on buffering; `commit` flushes the buffer as one
/// atomic batch request.
pub struct D1Cx<'cx> {
    client: &'cx mut D1Client,
    swap_buffer: Option<Vec<String>>,
}

/// Inline `$n` args as SQL literals, highest index first so `$1` never
/// clobbers `$10`.
fn inline_args(sql: &str, args: &[Arg<'_>]) -> String {
    let mut out = sql.to_string();
    for (i, arg) in args.iter().enumerate().rev() {
        let literal = match arg {
            Arg::Str(s) => D1Value::Text((*s).to_string()).literal(),
            Arg::I64(v) => v.to_string(),
        };
        out = out.replace(&format!("${}", i + 1), &literal);
    }
    out
}

/// Keyset scan state — same phase machine as the native SQLite backend
/// (single-phase for composite keys, which are non-null by construction),
/// with resume keys inlined as literals.
pub struct D1Scan {
    table: String,
    keys: Vec<String>,
    state: D1ScanState,
}

enum D1ScanState {
    Rowid { last: Option<i64> },
    NullKeys { last: Option<i64> },
    Keyed { last: Option<(D1Value, i64)> },
    Multi { last: Option<(Vec<D1Value>, i64)> },
    Done,
}

impl Backend for D1 {
    type Conn = D1Client;
    type Cx<'cx> = D1Cx<'cx>;
    // Owned decoded rows; the GAT lifetime is unused.
    type Row<'a> = D1Row;
    type RowWriter<'s> = D1RowWriter;
    type Scan = D1Scan;
    type FkState = ();

    fn prepare_conn(_conn: &mut Self::Conn) -> Result<(), MigrateError> {
        Ok(())
    }

    /// Claim row instead of an advisory lock. A crashed run leaves the claim
    /// held — the error says how to clear it, and clearing it is a human
    /// decision (the crash may still be running elsewhere).
    fn lock(conn: &mut Self::Conn) -> Result<(), MigrateError> {
        conn.request(
            "CREATE TABLE IF NOT EXISTS _typemigrate_lock \
             (id INTEGER PRIMARY KEY CHECK (id = 1), acquired_at TEXT NOT NULL)",
        )?;
        conn.request("INSERT INTO _typemigrate_lock (id, acquired_at) VALUES (1, datetime('now'))")
            .map_err(|_| {
                MigrateError::new(
                    "another migration run holds the D1 lock (or a crashed run left it held): \
                 clear with `DELETE FROM _typemigrate_lock` once you are sure nothing is running",
                )
            })?;
        Ok(())
    }

    fn unlock(conn: &mut Self::Conn) -> Result<(), MigrateError> {
        conn.request("DELETE FROM _typemigrate_lock")?;
        Ok(())
    }

    fn begin(conn: &mut Self::Conn) -> Result<Self::Cx<'_>, MigrateError> {
        Ok(D1Cx {
            client: conn,
            swap_buffer: None,
        })
    }

    fn commit(cx: Self::Cx<'_>) -> Result<(), MigrateError> {
        if let Some(buffered) = cx.swap_buffer {
            // One batch request (atomic per D1's batch contract: sequential,
            // rolled back entirely on failure). defer_foreign_keys bridges
            // intra-batch ordering — a dropped old parent raises the
            // deferred counter, the consumed child's drop settles it — and
            // re-checks at commit, so a swap that broke referential
            // integrity fails the whole batch.
            let mut statements = vec!["PRAGMA defer_foreign_keys = on".to_string()];
            statements.extend(buffered);
            cx.client.request(&statements.join(";\n"))?;
        }
        Ok(())
    }

    fn conn_batch(conn: &mut Self::Conn, sql: &str) -> Result<(), MigrateError> {
        conn.request(sql)?;
        Ok(())
    }

    fn conn_query_each(
        conn: &mut Self::Conn,
        sql: &str,
        args: &[Arg<'_>],
        f: &mut dyn FnMut(&Self::Row<'_>) -> Result<(), MigrateError>,
    ) -> Result<(), MigrateError> {
        let results = conn.request(&inline_args(sql, args))?;
        let first = results.into_iter().next().unwrap_or(Json::Null);
        for row in rows_of(first)? {
            f(&row)?;
        }
        Ok(())
    }

    fn execute(cx: &mut Self::Cx<'_>, sql: &str, args: &[Arg<'_>]) -> Result<(), MigrateError> {
        let sql = inline_args(sql, args);
        match &mut cx.swap_buffer {
            None => {
                cx.client.request(&sql)?;
            }
            Some(buffer) => {
                buffer.push(sql);
            }
        }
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
        let mut statements = Vec::new();
        for group in rows.chunks(INSERT_ROWS_PER_STMT) {
            let mut tuples = Vec::with_capacity(group.len());
            for row in group {
                let mut writer = D1RowWriter::default();
                row.bind_row(&mut writer)?;
                let literals = writer
                    .0
                    .iter()
                    .map(D1Value::literal)
                    .collect::<Vec<_>>()
                    .join(", ");
                tuples.push(format!("({literals})"));
            }
            statements.push(format!(
                "INSERT INTO \"{table}\" ({columns}) VALUES {}",
                tuples.join(", ")
            ));
        }
        // Shadow-only writes: one request per chunk, crash-safe without a
        // transaction (a stranded shadow is dropped-if-exists on restart).
        cx.client.request(&statements.join(";\n"))?;
        Ok(())
    }

    fn open_scan(
        _cx: &mut Self::Cx<'_>,
        table: &str,
        key: Option<&ScanKey>,
        _tag: &str,
    ) -> Result<Self::Scan, MigrateError> {
        Ok(D1Scan {
            table: table.to_string(),
            keys: key
                .map(|k| k.columns.iter().map(|(n, _)| n.to_string()).collect())
                .unwrap_or_default(),
            state: match key {
                None => D1ScanState::Rowid { last: None },
                Some(k) if k.columns.len() == 1 => D1ScanState::NullKeys { last: None },
                Some(_) => D1ScanState::Multi { last: None },
            },
        })
    }

    fn scan_chunk(
        cx: &mut Self::Cx<'_>,
        scan: &mut Self::Scan,
        f: &mut dyn FnMut(&Self::Row<'_>) -> Result<(), MigrateError>,
    ) -> Result<usize, MigrateError> {
        loop {
            let key = scan.keys.first().cloned().unwrap_or_default();
            let sql = match &scan.state {
                D1ScanState::Done => return Ok(0),
                D1ScanState::Rowid { last } => {
                    let cond = match last {
                        Some(r) => format!("WHERE rowid > {r} "),
                        None => String::new(),
                    };
                    format!(
                        "SELECT rowid AS __tm_rowid, * FROM \"{}\" {cond}\
                         ORDER BY rowid LIMIT {FETCH_CHUNK}",
                        scan.table
                    )
                }
                D1ScanState::NullKeys { last } => {
                    let cond = match last {
                        Some(r) => format!("AND rowid > {r} "),
                        None => String::new(),
                    };
                    format!(
                        "SELECT rowid AS __tm_rowid, * FROM \"{}\" \
                         WHERE \"{key}\" IS NULL {cond}\
                         ORDER BY rowid LIMIT {FETCH_CHUNK}",
                        scan.table
                    )
                }
                D1ScanState::Keyed { last } => match last {
                    Some((value, rowid)) => format!(
                        "SELECT rowid AS __tm_rowid, * FROM \"{}\" \
                         WHERE \"{key}\" IS NOT NULL AND (\"{key}\", rowid) > ({}, {rowid}) \
                         ORDER BY \"{key}\", rowid LIMIT {FETCH_CHUNK}",
                        scan.table,
                        value.literal()
                    ),
                    None => format!(
                        "SELECT rowid AS __tm_rowid, * FROM \"{}\" \
                         WHERE \"{key}\" IS NOT NULL \
                         ORDER BY \"{key}\", rowid LIMIT {FETCH_CHUNK}",
                        scan.table
                    ),
                },
                D1ScanState::Multi { last } => {
                    let cols = scan
                        .keys
                        .iter()
                        .map(|k| format!("\"{k}\""))
                        .collect::<Vec<_>>()
                        .join(", ");
                    match last {
                        Some((values, rowid)) => {
                            let literals = values
                                .iter()
                                .map(D1Value::literal)
                                .collect::<Vec<_>>()
                                .join(", ");
                            format!(
                                "SELECT rowid AS __tm_rowid, * FROM \"{}\" \
                                 WHERE ({cols}, rowid) > ({literals}, {rowid}) \
                                 ORDER BY {cols}, rowid LIMIT {FETCH_CHUNK}",
                                scan.table
                            )
                        }
                        None => format!(
                            "SELECT rowid AS __tm_rowid, * FROM \"{}\" \
                             ORDER BY {cols}, rowid LIMIT {FETCH_CHUNK}",
                            scan.table
                        ),
                    }
                }
            };

            let results = cx.client.request(&sql)?;
            let rows = rows_of(results.into_iter().next().unwrap_or(Json::Null))?;
            let count = rows.len();
            let mut last_rowid = 0i64;
            let mut last_key = D1Value::Null;
            let mut last_keys: Vec<D1Value> = Vec::new();
            for row in &rows {
                last_rowid = row
                    .get("__tm_rowid")
                    .and_then(Json::as_i64)
                    .ok_or_else(|| MigrateError::new("D1 row missing __tm_rowid"))?;
                match &scan.state {
                    D1ScanState::Keyed { .. } => {
                        let cell = row.get(key.as_str()).unwrap_or(&Json::Null);
                        last_key = D1Value::from_json(cell)?;
                    }
                    D1ScanState::Multi { .. } => {
                        last_keys = scan
                            .keys
                            .iter()
                            .map(|k| D1Value::from_json(row.get(k.as_str()).unwrap_or(&Json::Null)))
                            .collect::<Result<_, _>>()?;
                    }
                    _ => {}
                }
                f(row)?;
            }

            scan.state = match (&scan.state, count) {
                (D1ScanState::Rowid { .. }, n) if n == FETCH_CHUNK => D1ScanState::Rowid {
                    last: Some(last_rowid),
                },
                (D1ScanState::Rowid { .. }, _) => D1ScanState::Done,
                (D1ScanState::NullKeys { .. }, n) if n == FETCH_CHUNK => D1ScanState::NullKeys {
                    last: Some(last_rowid),
                },
                (D1ScanState::NullKeys { .. }, _) => D1ScanState::Keyed { last: None },
                (D1ScanState::Keyed { .. }, n) if n == FETCH_CHUNK => D1ScanState::Keyed {
                    last: Some((last_key, last_rowid)),
                },
                (D1ScanState::Keyed { .. }, _) => D1ScanState::Done,
                (D1ScanState::Multi { .. }, n) if n == FETCH_CHUNK => D1ScanState::Multi {
                    last: Some((last_keys, last_rowid)),
                },
                (D1ScanState::Multi { .. }, _) => D1ScanState::Done,
                (D1ScanState::Done, _) => D1ScanState::Done,
            };

            if count > 0 {
                return Ok(count);
            }
            if matches!(scan.state, D1ScanState::Done) {
                return Ok(0);
            }
        }
    }

    fn close_scan(_cx: &mut Self::Cx<'_>, _scan: Self::Scan) -> Result<(), MigrateError> {
        Ok(())
    }

    /// The "swap begins" signal: buffer everything from here to `commit`.
    fn fk_prepare_swap(
        cx: &mut Self::Cx<'_>,
        _tables: &[&str],
    ) -> Result<Self::FkState, MigrateError> {
        cx.swap_buffer = Some(Vec::new());
        Ok(())
    }

    /// Nothing to do: FK deferral is re-checked when the flush commits.
    fn fk_finish_swap(
        _cx: &mut Self::Cx<'_>,
        _state: Self::FkState,
        _renamed: &[&str],
        _dropped: &[&str],
    ) -> Result<(), MigrateError> {
        Ok(())
    }

    fn create_table_sql(schema: &Schema, name: Option<&str>, step_shadows: &[&str]) -> String {
        // Shadow-mapped REFERENCES: see the module docs — the parent's swap
        // rename carries these clauses to the final name.
        dialect::create_table_sql(schema, name, step_shadows)
    }

    fn log_ddl(prefix: &str) -> String {
        dialect::log_ddl(prefix)
    }

    fn frontier_ddl(prefix: &str) -> String {
        dialect::frontier_ddl(prefix)
    }

    fn insert_log_sql(prefix: &str) -> String {
        dialect::insert_log_sql(prefix)
    }

    fn edge_run(edge: &MigrationEdge) -> RunFn<Self> {
        edge.run_d1
    }
}
