//! Type-erased migration edges: the registration currency between trait
//! impls and the graph builder, and the per-edge execution glue.

use crate::column::JoinSpec;
use crate::error::MigrateError;
use crate::migrate::{Migrate, MigrateDown};
use crate::row::ToRow;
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
    type From: Source;
    type On: JoinSpec<Self::From>;
    fn transform(unit: Self::From) -> Result<Vec<M>, MigrateError>;
}

struct ForwardBody;
impl<M: Migrate + ToRow> EdgeBody<M> for ForwardBody {
    type From = M::From;
    type On = M::On;
    fn transform(unit: M::From) -> Result<Vec<M>, MigrateError> {
        M::migrate(unit).into_rows()
    }
}

struct ReverseBody;
impl<M: MigrateDown + ToRow> EdgeBody<M> for ReverseBody {
    type From = M::From;
    type On = M::On;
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

    let tag = format!("tm_cursor_{}", M::VERSION_ID);
    let mut stream = <B::On as JoinSpec<B::From>>::open(cx, &tag)?;
    loop {
        let chunk = <B::On as JoinSpec<B::From>>::next_chunk(&mut stream, cx)?;
        if chunk.is_empty() {
            break;
        }
        for unit in chunk {
            for out in B::transform(unit)? {
                cx.txn.execute(&insert, &out.values())?;
            }
        }
    }
    // Cursors must be closed before the step's swap: an open cursor pins its
    // table and DROP TABLE fails, even within the owning transaction.
    <B::On as JoinSpec<B::From>>::close(stream, cx)?;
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
