//! The backend seam: everything a database must provide so codecs, edges,
//! and the runner are written once, backend-agnostically.
//!
//! Two axes, one trait: the *codec* surface (`Row`/`RowWriter` + the
//! per-backend `FromColumn`/`ToColumn` blankets) and the *executor* surface
//! (transactions, scans, bulk writes, swap-time FK strategy, ledger SQL
//! dialect). Adding a backend means implementing [`Backend`] plus giving
//! wire impls to crate types (`Id`) — no derive changes, no user-code
//! changes, no runner changes.
//!
//! SQL strings cross this trait in one canonical dialect: double-quoted
//! identifiers and `$n` placeholders. Backends whose native placeholder
//! syntax differs (SQLite: `?n`) rewrite at execution.
//!
//! Both backends are compiled unconditionally for now; feature-gating lands
//! with the D1/wasm transport, where it stops being cfg noise and starts
//! being forced (the `postgres` crate does not build on wasm).

pub mod d1;
pub mod pg;
pub mod sqlite;

use crate::edge::{MigrationEdge, RunFn};
use crate::error::MigrateError;
use crate::row::ToRow;
use crate::table::Schema;

/// Rows fetched per scan chunk — the unit reads interleave with writes at.
pub(crate) const FETCH_CHUNK: usize = 1024;

/// A parameter value for runner SQL. Deliberately tiny: the ledger only
/// binds identifiers and counters; row data flows through `ToRow`, not here.
#[derive(Debug, Clone, Copy)]
pub enum Arg<'a> {
    Str(&'a str),
    I64(i64),
}

/// Key ordering for a merge-join scan: one or more columns, in join-key
/// order. `is_text` lets a backend pick a collation matching Rust's
/// byte-order `Ord` on `String` (Postgres: `COLLATE "C"`; SQLite: BINARY is
/// already the default). Multi-column keys are guaranteed non-null by the
/// `NonNull` bound on composite `ColumnSet`s, so backends may keyset over
/// them in a single phase.
#[derive(Debug, Clone)]
pub struct ScanKey {
    pub columns: Vec<(&'static str, bool)>,
}

/// A database backend. All methods are associated functions over explicit
/// connection/transaction handles — the runner owns the control flow, the
/// backend owns the dialect and the wire.
pub trait Backend: Sized + 'static {
    /// Connection handle (`postgres::Client`, `rusqlite::Connection`).
    type Conn;
    /// In-transaction execution handle — one per step; edges run inside it.
    type Cx<'cx>;
    /// Borrowed row handle rows are decoded from.
    type Row<'a>;
    /// Per-row collector rows are encoded into.
    type RowWriter<'s>;
    /// State of one open source scan (cursor name / keyset position).
    type Scan;
    /// What the swap-time FK strategy carries between prepare and finish.
    type FkState;

    // ----- connection & transaction -----

    /// One-time connection setup before a run (SQLite: FK enforcement off
    /// for the swap, busy timeout). Idempotent.
    fn prepare_conn(conn: &mut Self::Conn) -> Result<(), MigrateError>;
    /// Serialize concurrent runner instances (Postgres: advisory lock;
    /// SQLite: single-writer nature + immediate transactions).
    fn lock(conn: &mut Self::Conn) -> Result<(), MigrateError>;
    fn unlock(conn: &mut Self::Conn) -> Result<(), MigrateError>;
    fn begin(conn: &mut Self::Conn) -> Result<Self::Cx<'_>, MigrateError>;
    fn commit(cx: Self::Cx<'_>) -> Result<(), MigrateError>;
    fn conn_batch(conn: &mut Self::Conn, sql: &str) -> Result<(), MigrateError>;
    fn conn_query_each(
        conn: &mut Self::Conn,
        sql: &str,
        args: &[Arg<'_>],
        f: &mut dyn FnMut(&Self::Row<'_>) -> Result<(), MigrateError>,
    ) -> Result<(), MigrateError>;

    // ----- in-step execution -----

    fn execute(cx: &mut Self::Cx<'_>, sql: &str, args: &[Arg<'_>]) -> Result<(), MigrateError>;
    /// Bulk-insert one fetch chunk's outputs (Postgres: one binary `COPY`;
    /// SQLite: one cached prepared INSERT per row — in-process, no RTT).
    fn write_chunk<T: ToRow<Self>>(
        cx: &mut Self::Cx<'_>,
        schema: &Schema,
        table: &str,
        rows: &[T],
    ) -> Result<(), MigrateError>;
    /// Open a streaming scan over `table`, ordered by `key` when given
    /// (merge-joins require it), in whole-row chunks. Scans read the step
    /// transaction's snapshot.
    fn open_scan(
        cx: &mut Self::Cx<'_>,
        table: &str,
        key: Option<&ScanKey>,
        tag: &str,
    ) -> Result<Self::Scan, MigrateError>;
    /// Deliver the next chunk of rows to `f`, returning how many. Contract:
    /// returns `0` only at exhaustion (a backend with internal phases keeps
    /// going until it has at least one row or is truly done).
    fn scan_chunk(
        cx: &mut Self::Cx<'_>,
        scan: &mut Self::Scan,
        f: &mut dyn FnMut(&Self::Row<'_>) -> Result<(), MigrateError>,
    ) -> Result<usize, MigrateError>;
    /// Release the scan. Must happen before the swap where the backend pins
    /// scanned tables (Postgres: an open cursor blocks `DROP TABLE`).
    fn close_scan(cx: &mut Self::Cx<'_>, scan: Self::Scan) -> Result<(), MigrateError>;

    // ----- swap-time FK strategy -----

    /// Called before a step's swap with every table about to be replaced or
    /// dropped. Postgres detaches incoming FK constraints (they'd pin the
    /// tables); SQLite has FK enforcement off at the connection level and
    /// does nothing here.
    fn fk_prepare_swap(
        cx: &mut Self::Cx<'_>,
        tables: &[&str],
    ) -> Result<Self::FkState, MigrateError>;
    /// Called after the swap. Postgres re-adds the detached constraints
    /// (shadow referrers mapped to their post-rename names, dropped
    /// referrers skipped); SQLite runs `PRAGMA foreign_key_check` so a swap
    /// that broke referential integrity fails the step instead of
    /// committing.
    fn fk_finish_swap(
        cx: &mut Self::Cx<'_>,
        state: Self::FkState,
        renamed: &[&str],
        dropped: &[&str],
    ) -> Result<(), MigrateError>;

    // ----- dialect -----

    /// `step_shadows`: tables of the current step that presently exist as
    /// shadows (`<table>__next`). Backends whose FK clauses bind to table
    /// OBJECTS (D1: enforcement can't be disabled, and clauses follow
    /// renames) must point REFERENCES at the shadow so the swap rename
    /// carries them to the final name; name-resolving backends ignore it.
    fn create_table_sql(schema: &Schema, name: Option<&str>, step_shadows: &[&str]) -> String;
    fn log_ddl(prefix: &str) -> String;
    fn frontier_ddl(prefix: &str) -> String;
    /// Parameterized one-log-row insert: `$1` step_id, `$2` run_id,
    /// `$3` direction, `$4` edges JSON, `$5` code_hash. Timestamps are the
    /// backend's own now-expression.
    fn insert_log_sql(prefix: &str) -> String;

    // ----- edge dispatch -----

    /// Select this backend's run fn from a type-erased edge.
    fn edge_run(edge: &MigrationEdge) -> RunFn<Self>;
}
