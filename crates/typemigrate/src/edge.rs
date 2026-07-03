//! Type-erased migration edges: the registration currency between trait
//! impls and the graph builder, and the per-edge execution glue.

use crate::error::MigrateError;
use crate::migrate::{Migrate, MigrateDown};
use crate::row::{FromRow, ToRow};
use crate::rows::IntoRows;
use crate::source::{Source, TableRef, table_ref};
use crate::table::{Schema, Table};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeColor {
    Forward,
    Reverse,
}

/// Suffix convention for a step's shadow tables.
pub fn shadow_name(table: &str) -> String {
    format!("{table}__next")
}

/// Handle through which a type-erased edge runs: the step's transaction.
/// Sources are read from their canonical tables; outputs are written to the
/// target's shadow table — the swap happens after all edges of the step ran.
pub struct StepContext<'a, 'conn> {
    pub txn: &'a mut postgres::Transaction<'conn>,
}

pub type RunFn = fn(&mut StepContext<'_, '_>) -> Result<(), MigrateError>;

/// How a `Migrate::From` source is streamed out of the database. Implemented
/// per version struct by `#[derive(Table)]` (deliberately per-type, not
/// blanket — a blanket over `T: Table + FromRow` overlaps the `Grouped` impl
/// under intercrate coherence rules, same as `Source`), delegating to the
/// helpers below; and for `Grouped` (ordered merge-join — not yet
/// implemented).
///
/// Chunked rather than callback-based so the caller can interleave reads and
/// writes on the one connection: fetch a bounded batch, transform it, insert,
/// repeat. Memory is O(chunk), never O(table).
pub trait FetchRows: Source + Sized {
    /// Open the source stream (e.g. `DECLARE <cursor> CURSOR`).
    fn open(cx: &mut StepContext<'_, '_>, cursor: &str) -> Result<(), MigrateError>;
    /// Fetch the next batch of source units; empty means exhausted.
    fn fetch_chunk(cx: &mut StepContext<'_, '_>, cursor: &str) -> Result<Vec<Self>, MigrateError>;
}

const FETCH_CHUNK: usize = 1024;

/// [`FetchRows::open`] for a single-struct source: a server-side cursor
/// inside the step's transaction reads one consistent snapshot and streams
/// without OFFSET re-scans (this subsumes the keyset-pagination idea from the
/// plan: same memory bound, simpler, and snapshot-consistent by
/// construction).
pub fn open_single_source<T: Table>(
    cx: &mut StepContext<'_, '_>,
    cursor: &str,
) -> Result<(), MigrateError> {
    cx.txn
        .execute(&format!("DECLARE \"{cursor}\" CURSOR FOR SELECT * FROM \"{}\"", T::NAME), &[])?;
    Ok(())
}

/// [`FetchRows::fetch_chunk`] for a single-struct source.
pub fn fetch_single_source_chunk<T: Table + FromRow>(
    cx: &mut StepContext<'_, '_>,
    cursor: &str,
) -> Result<Vec<T>, MigrateError> {
    let rows = cx.txn.query(&format!("FETCH FORWARD {FETCH_CHUNK} FROM \"{cursor}\""), &[])?;
    rows.iter().map(T::from_row).collect()
}

impl<A: Table, B: Table> FetchRows for crate::source::Grouped<A, B> {
    fn open(_cx: &mut StepContext<'_, '_>, _cursor: &str) -> Result<(), MigrateError> {
        // TODO(v1-runner): two cursors ordered by the declared join key
        // (`Migrate::On`), zipped as a streaming merge-join — one group in
        // memory at a time.
        todo!("Grouped sources: ordered merge-join")
    }

    fn fetch_chunk(_cx: &mut StepContext<'_, '_>, _cursor: &str) -> Result<Vec<Self>, MigrateError> {
        todo!("Grouped sources: ordered merge-join")
    }
}

/// One `Migrate`/`MigrateDown` impl, type-erased. `from` has one entry per
/// source table (two for a `Grouped` join — multiple in-edges in the graph).
/// Registration is flat and per-impl; step grouping is computed by the graph
/// builder, never declared.
#[derive(Debug, Clone)]
pub struct MigrationEdge {
    pub from: Vec<TableRef>,
    /// Schema constructors parallel to `from` — the runner needs source DDL
    /// to create genesis roots, which are never edge targets.
    pub from_schemas: Vec<fn() -> Schema>,
    pub to: TableRef,
    pub color: EdgeColor,
    /// Target schema, for deriving `CREATE TABLE <name>__next`.
    pub schema: fn() -> Schema,
    pub run: RunFn,
}

impl MigrationEdge {
    pub fn forward<M>() -> Self
    where
        M: Migrate + ToRow,
        M::From: FetchRows,
    {
        Self {
            from: <M::From as Source>::tables(),
            from_schemas: <M::From as Source>::schemas(),
            to: table_ref::<M>(),
            color: EdgeColor::Forward,
            schema: M::schema,
            run: run_edge::<M, ForwardBody>,
        }
    }

    pub fn reverse<M>() -> Self
    where
        M: MigrateDown + ToRow,
        M::From: FetchRows,
    {
        Self {
            from: <M::From as Source>::tables(),
            from_schemas: <M::From as Source>::schemas(),
            to: table_ref::<M>(),
            color: EdgeColor::Reverse,
            schema: M::schema,
            run: run_edge::<M, ReverseBody>,
        }
    }
}

/// Selects which trait's `migrate` body an erased edge runs. `Migrate` and
/// `MigrateDown` are distinct traits (that's what makes edge color
/// type-derived), so the shared streaming loop is generic over this hook.
trait EdgeBody<M: Table + ToRow> {
    type From: FetchRows;
    fn transform(unit: Self::From) -> Result<Vec<M>, MigrateError>;
}

struct ForwardBody;
impl<M: Migrate + ToRow> EdgeBody<M> for ForwardBody
where
    M::From: FetchRows,
{
    type From = M::From;
    fn transform(unit: M::From) -> Result<Vec<M>, MigrateError> {
        M::migrate(unit).into_rows()
    }
}

struct ReverseBody;
impl<M: MigrateDown + ToRow> EdgeBody<M> for ReverseBody
where
    M::From: FetchRows,
{
    type From = M::From;
    fn transform(unit: M::From) -> Result<Vec<M>, MigrateError> {
        M::migrate_down(unit).into_rows()
    }
}

/// The streaming loop shared by every edge: cursor out of the source(s),
/// `migrate` per unit, insert into the target's shadow table.
// TODO(v1): batched INSERT is correct but slow; switch to COPY (binary or
// text) once the end-to-end path is proven.
fn run_edge<M, B>(cx: &mut StepContext<'_, '_>) -> Result<(), MigrateError>
where
    M: Table + ToRow,
    B: EdgeBody<M>,
{
    let schema = M::schema();
    let columns = schema
        .columns
        .iter()
        .map(|c| format!("\"{}\"", c.name))
        .collect::<Vec<_>>()
        .join(", ");
    let params = (1..=schema.columns.len())
        .map(|i| format!("${i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let insert = format!(
        "INSERT INTO \"{}\" ({columns}) VALUES ({params})",
        shadow_name(schema.table)
    );
    let insert = cx.txn.prepare(&insert)?;

    let cursor = format!("tm_cursor_{}", M::VERSION_ID);
    B::From::open(cx, &cursor)?;
    loop {
        let chunk = B::From::fetch_chunk(cx, &cursor)?;
        if chunk.is_empty() {
            break;
        }
        for unit in chunk {
            for out in B::transform(unit)? {
                cx.txn.execute(&insert, &out.values())?;
            }
        }
    }
    cx.txn.execute(&format!("CLOSE \"{cursor}\""), &[])?;
    Ok(())
}

/// Flat, explicit edge registration — the fallback surface from PLAN.md.
/// Grouping and ordering are still computed by the graph builder; this list
/// only enumerates which impls exist.
// TODO(v1): `#[migration]` self-registration via `inventory` supersedes the
// need to keep this list by hand.
#[macro_export]
macro_rules! migrations {
    ( up: [ $($up:ty),* $(,)? ] $(, down: [ $($down:ty),* $(,)? ])? $(,)? ) => {{
        let mut edges: ::std::vec::Vec<$crate::edge::MigrationEdge> = ::std::vec::Vec::new();
        $( edges.push($crate::edge::MigrationEdge::forward::<$up>()); )*
        $($( edges.push($crate::edge::MigrationEdge::reverse::<$down>()); )*)?
        edges
    }};
}
