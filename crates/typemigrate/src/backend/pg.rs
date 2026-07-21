//! The Postgres backend: server-side cursors for scans, binary `COPY` for
//! writes (measured ~28x over per-row INSERT — network round trips), an
//! advisory lock for run exclusion, and catalog-driven FK detach/re-attach
//! around swaps.

use postgres::types::{FromSql, ToSql};

use super::{Arg, Backend, FETCH_CHUNK, ScanKey};
use crate::edge::{MigrationEdge, RunFn, shadow_name};
use crate::error::MigrateError;
use crate::row::{FromColumn, ToColumn, ToRow};
use crate::table::Schema;

/// Fixed key for `pg_advisory_lock`, held for the whole run so concurrent
/// instances cannot race the swap.
pub const ADVISORY_LOCK_KEY: i64 = 0x7479_7065_6d69_6772; // "typemigr"

pub struct Postgres;

/// Collects one row's values as wire-format params (the exact shape binary
/// `COPY` consumes).
#[derive(Default)]
pub struct PgRowWriter<'s>(pub Vec<&'s (dyn ToSql + Sync)>);

/// ONE blanket per backend, over the backend's native decode trait —
/// competing generic blankets would overlap under intercrate coherence, so
/// crate types (`Id`) participate via their own wire impls instead.
impl<T: for<'a> FromSql<'a>> FromColumn<Postgres> for T {
    fn from_column(row: &postgres::Row, name: &str) -> Result<Self, MigrateError> {
        row.try_get(name).map_err(MigrateError::from)
    }
}

impl<T: ToSql + Sync> ToColumn<Postgres> for T {
    fn to_column<'s>(&'s self, writer: &mut PgRowWriter<'s>) -> Result<(), MigrateError> {
        writer.0.push(self);
        Ok(())
    }
}

fn params<'a>(args: &'a [Arg<'_>]) -> Vec<&'a (dyn ToSql + Sync)> {
    args.iter()
        .map(|arg| match arg {
            Arg::Str(s) => s as &(dyn ToSql + Sync),
            Arg::I64(i) => i as &(dyn ToSql + Sync),
        })
        .collect()
}

/// `ORDER BY` clause matching Rust-side `Ord` on the decoded key:
/// - `NULLS FIRST`, because `Option`'s `Ord` puts `None` first;
/// - `COLLATE "C"` for text keys, because the merge compares `String`s by
///   bytes — locale collation on the SQL side would disagree and silently
///   break group boundaries.
fn order_clause(key: &ScanKey) -> String {
    key.columns
        .iter()
        .map(|(column, is_text)| {
            if *is_text {
                format!("\"{column}\" COLLATE \"C\" ASC NULLS FIRST")
            } else {
                format!("\"{column}\" ASC NULLS FIRST")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl Backend for Postgres {
    type Conn = postgres::Client;
    type Cx<'cx> = postgres::Transaction<'cx>;
    // postgres::Row is owned; the GAT lifetime is simply unused here.
    type Row<'a> = postgres::Row;
    type RowWriter<'s> = PgRowWriter<'s>;
    /// Cursor name — server-side state needs none of ours.
    type Scan = String;
    /// Detached constraints: (referrer, constraint name, definition).
    type FkState = Vec<(String, String, String)>;

    fn prepare_conn(_conn: &mut Self::Conn) -> Result<(), MigrateError> {
        Ok(())
    }

    fn lock(conn: &mut Self::Conn) -> Result<(), MigrateError> {
        conn.query("SELECT pg_advisory_lock($1)", &[&ADVISORY_LOCK_KEY])?;
        Ok(())
    }

    fn unlock(conn: &mut Self::Conn) -> Result<(), MigrateError> {
        conn.query("SELECT pg_advisory_unlock($1)", &[&ADVISORY_LOCK_KEY])?;
        Ok(())
    }

    fn begin(conn: &mut Self::Conn) -> Result<Self::Cx<'_>, MigrateError> {
        Ok(conn.transaction()?)
    }

    fn commit(cx: Self::Cx<'_>) -> Result<(), MigrateError> {
        Ok(cx.commit()?)
    }

    fn conn_batch(conn: &mut Self::Conn, sql: &str) -> Result<(), MigrateError> {
        Ok(conn.batch_execute(sql)?)
    }

    fn conn_query_each(
        conn: &mut Self::Conn,
        sql: &str,
        args: &[Arg<'_>],
        f: &mut dyn FnMut(&Self::Row<'_>) -> Result<(), MigrateError>,
    ) -> Result<(), MigrateError> {
        for row in conn.query(sql, &params(args))? {
            f(&row)?;
        }
        Ok(())
    }

    fn execute(cx: &mut Self::Cx<'_>, sql: &str, args: &[Arg<'_>]) -> Result<(), MigrateError> {
        cx.execute(sql, &params(args))?;
        Ok(())
    }

    /// One binary `COPY` per chunk, not per edge: an active `COPY` occupies
    /// the connection, and everything runs on the one connection inside the
    /// step's transaction (shadow tables are invisible anywhere else).
    /// Trade-off: a constraint violation reports at the chunk's finish
    /// rather than pinpointing the row — acceptable since any error rolls
    /// back the whole step.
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
        let types: Vec<postgres::types::Type> =
            schema.columns.iter().map(|c| c.kind.pg_type()).collect();
        let sink = cx.copy_in(&format!(
            "COPY \"{table}\" ({columns}) FROM STDIN WITH (FORMAT binary)"
        ))?;
        let mut writer = postgres::binary_copy::BinaryCopyInWriter::new(sink, &types);
        for row in rows {
            let mut values = PgRowWriter::default();
            row.bind_row(&mut values)?;
            writer.write(&values.0)?;
        }
        writer.finish()?;
        Ok(())
    }

    fn open_scan(
        cx: &mut Self::Cx<'_>,
        table: &str,
        key: Option<&ScanKey>,
        tag: &str,
    ) -> Result<Self::Scan, MigrateError> {
        // A cursor inside the step's transaction reads one consistent
        // snapshot and streams without OFFSET re-scans.
        let order = match key {
            Some(key) => format!(" ORDER BY {}", order_clause(key)),
            None => String::new(),
        };
        cx.execute(
            &format!("DECLARE \"{tag}\" CURSOR FOR SELECT * FROM \"{table}\"{order}"),
            &[],
        )?;
        Ok(tag.to_string())
    }

    fn scan_chunk(
        cx: &mut Self::Cx<'_>,
        scan: &mut Self::Scan,
        f: &mut dyn FnMut(&Self::Row<'_>) -> Result<(), MigrateError>,
    ) -> Result<usize, MigrateError> {
        let rows = cx.query(&format!("FETCH FORWARD {FETCH_CHUNK} FROM \"{scan}\""), &[])?;
        for row in &rows {
            f(row)?;
        }
        Ok(rows.len())
    }

    fn close_scan(cx: &mut Self::Cx<'_>, scan: Self::Scan) -> Result<(), MigrateError> {
        cx.execute(&format!("CLOSE \"{scan}\""), &[])?;
        Ok(())
    }

    /// FOREIGN KEY constraints pin the tables they reference: DROP/RENAME in
    /// the swap would fail (or silently cascade). Capture and drop every FK
    /// pointing AT the swap's tables — from live tables and this step's
    /// shadows alike (pg_catalog sees both).
    fn fk_prepare_swap(
        cx: &mut Self::Cx<'_>,
        tables: &[&str],
    ) -> Result<Self::FkState, MigrateError> {
        let mut detached = Vec::new();
        for table in tables {
            let rows = cx.query(
                "SELECT conrelid::regclass::text AS referrer, conname::text AS name, \
                        pg_get_constraintdef(oid) AS def \
                 FROM pg_constraint WHERE contype = 'f' AND confrelid = $1::text::regclass",
                &[table],
            )?;
            for row in &rows {
                let (referrer, name, def): (String, String, String) =
                    (row.get("referrer"), row.get("name"), row.get("def"));
                cx.execute(
                    &format!("ALTER TABLE {referrer} DROP CONSTRAINT \"{name}\""),
                    &[],
                )?;
                detached.push((referrer, name, def));
            }
        }
        Ok(detached)
    }

    /// Re-add detached FKs after the swap: referrers that were shadows get
    /// mapped to their post-rename names; referrers dropped by the step are
    /// skipped (their constraints died with them). A re-add whose referenced
    /// table no longer exists fails loudly — an FK pointing at a dropped
    /// table is a conflict the developer must resolve, not silently discard.
    fn fk_finish_swap(
        cx: &mut Self::Cx<'_>,
        state: Self::FkState,
        renamed: &[&str],
        dropped: &[&str],
    ) -> Result<(), MigrateError> {
        for (referrer, name, def) in state {
            let bare = referrer.rsplit('.').next().unwrap_or(&referrer);
            if dropped.contains(&bare) {
                continue;
            }
            let target = renamed
                .iter()
                .find(|t| shadow_name(t) == bare)
                .map(|t| format!("\"{t}\""))
                .unwrap_or_else(|| referrer.clone());
            cx.execute(
                &format!("ALTER TABLE {target} ADD CONSTRAINT \"{name}\" {def}"),
                &[],
            )?;
        }
        Ok(())
    }

    fn create_table_sql(schema: &Schema, name: Option<&str>, _step_shadows: &[&str]) -> String {
        // FK objects are detached/re-attached around the swap instead —
        // definitions re-resolve by name to the swapped-in tables.
        schema.create_sql(name)
    }

    fn log_ddl(prefix: &str) -> String {
        crate::ledger::log_ddl(prefix)
    }

    fn frontier_ddl(prefix: &str) -> String {
        crate::ledger::frontier_ddl(prefix)
    }

    fn insert_log_sql(prefix: &str) -> String {
        format!(
            "INSERT INTO {prefix}_log (step_id, run_id, direction, edges, code_hash, status, \
             started_at, finished_at) \
             VALUES ($1, $2, $3, $4::text::jsonb, $5, 'applied', now(), now())"
        )
    }

    fn edge_run(edge: &MigrationEdge) -> RunFn<Self> {
        edge.run_pg
    }
}
