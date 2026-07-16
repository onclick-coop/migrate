//! Type-erased migration edges: the registration currency between trait
//! impls and the graph builder, and the per-edge execution glue.

use crate::backend::pg::{PgRowWriter, Postgres};
use crate::column::JoinSpec;
use crate::error::MigrateError;
use crate::migrate::{Migrate, MigrateDown};
use crate::row::ToRow;
use crate::rows::IntoRows;
use crate::source::{Source, TableRef, table_ref};
use crate::table::{Schema, Table};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    /// Full Rust path of the destination type (`core::any::type_name`).
    /// Diagnostic identity: lets version-id collisions name both culprit
    /// types, and lets identical re-registrations dedup silently.
    pub type_name: &'static str,
    /// Hash of the impl's tokens, stamped by `#[migration]` at expansion
    /// (empty for manifest/hand-built edges — drift detection off). NOT
    /// part of step identity: a changed hash after application is a drift
    /// *warning*, never a re-run.
    pub code_hash: &'static str,
}

impl MigrationEdge {
    pub fn forward<M>() -> Self
    where
        M: Migrate + ToRow<Postgres>,
    {
        // Post-monomorphization generation witness (stable inline-const):
        // fires for EVERY registration path — including manifest-style
        // `migrations![...]`, which never runs the `#[migration]` macro and
        // would otherwise skip the build-time check.
        const {
            assert!(
                M::GENERATION > <M::From as Source>::MAX_GENERATION,
                "generation witness violated: a forward migration's target GENERATION must be \
                 greater than every source's"
            )
        };
        Self {
            from: <M::From as Source>::tables(),
            from_schemas: <M::From as Source>::schemas(),
            to: table_ref::<M>(),
            color: EdgeColor::Forward,
            schema: M::schema,
            run: run_edge::<M, ForwardBody>,
            type_name: core::any::type_name::<M>(),
            code_hash: "",
        }
    }

    pub fn reverse<M>() -> Self
    where
        M: MigrateDown + ToRow<Postgres>,
    {
        // As `forward`: the witness net that covers manifest registration.
        const {
            assert!(
                M::GENERATION < <M::From as Source>::MIN_GENERATION,
                "generation witness violated: a reverse migration's target GENERATION must be \
                 less than every source's"
            )
        };
        Self {
            from: <M::From as Source>::tables(),
            from_schemas: <M::From as Source>::schemas(),
            to: table_ref::<M>(),
            color: EdgeColor::Reverse,
            schema: M::schema,
            run: run_edge::<M, ReverseBody>,
            type_name: core::any::type_name::<M>(),
            code_hash: "",
        }
    }
}

/// Selects which trait's `migrate` body an erased edge runs. `Migrate` and
/// `MigrateDown` are distinct traits (that's what makes edge color
/// type-derived), so the shared streaming loop is generic over this hook.
trait EdgeBody<M: Table + ToRow<Postgres>> {
    type From: Source;
    type On: JoinSpec<Self::From>;
    fn transform(unit: Self::From) -> Result<Vec<M>, MigrateError>;
}

struct ForwardBody;
impl<M: Migrate + ToRow<Postgres>> EdgeBody<M> for ForwardBody {
    type From = M::From;
    type On = M::On;
    fn transform(unit: M::From) -> Result<Vec<M>, MigrateError> {
        M::migrate(unit).into_rows()
    }
}

struct ReverseBody;
impl<M: MigrateDown + ToRow<Postgres>> EdgeBody<M> for ReverseBody {
    type From = M::From;
    type On = M::On;
    fn transform(unit: M::From) -> Result<Vec<M>, MigrateError> {
        M::migrate_down(unit).into_rows()
    }
}

/// The streaming loop shared by every edge: cursor out of the source(s),
/// `migrate` per unit, binary-`COPY` the outputs into the target's shadow
/// table.
///
/// One `COPY` per fetch chunk, not per edge: an active `COPY` occupies the
/// connection, and everything must run on the one connection inside the
/// step's transaction (shadow tables are invisible anywhere else) — so the
/// stream is FETCH a chunk, transform (pure, no connection needed), stream
/// the outputs through a `COPY`, finish it, FETCH the next. Begin/end
/// overhead amortizes over ~1024 source rows; memory stays O(chunk).
///
/// Trade-off vs per-row INSERT (measured ~28x: 43.4s -> 1.5s for 300k rows,
/// see bulk_throughput_against_postgres): a constraint violation reports at
/// the chunk's finish rather than pinpointing the offending row — acceptable
/// since any error rolls back the whole step.
fn run_edge<M, B>(cx: &mut StepContext<'_, '_>) -> Result<(), MigrateError>
where
    M: Table + ToRow<Postgres>,
    B: EdgeBody<M>,
{
    let schema = M::schema();
    let columns = schema
        .columns
        .iter()
        .map(|c| format!("\"{}\"", c.name))
        .collect::<Vec<_>>()
        .join(", ");
    let types: Vec<postgres::types::Type> =
        schema.columns.iter().map(|c| c.kind.pg_type()).collect();
    let copy = format!(
        "COPY \"{}\" ({columns}) FROM STDIN WITH (FORMAT binary)",
        shadow_name(schema.table)
    );

    let tag = format!("tm_cursor_{}", M::VERSION_ID);
    let mut stream = <B::On as JoinSpec<B::From>>::open(cx, &tag)?;
    loop {
        let chunk = <B::On as JoinSpec<B::From>>::next_chunk(&mut stream, cx)?;
        if chunk.is_empty() {
            break;
        }
        let sink = cx.txn.copy_in(&copy)?;
        let mut writer = postgres::binary_copy::BinaryCopyInWriter::new(sink, &types);
        for unit in chunk {
            for out in B::transform(unit)? {
                let mut row = PgRowWriter::default();
                out.bind_row(&mut row)?;
                writer.write(&row.0)?;
            }
        }
        writer.finish()?;
    }
    // Cursors must be closed before the step's swap: an open cursor pins its
    // table and DROP TABLE fails, even within the owning transaction.
    <B::On as JoinSpec<B::From>>::close(stream, cx)?;
    Ok(())
}

/// One `#[migration]`-registered impl: a factory rather than the edge itself,
/// because `inventory` submissions must be const-constructible (a fn pointer
/// is; a `MigrationEdge` with its `Vec`s is not). Collected by
/// [`MigrationGraph::from_registry`](crate::MigrationGraph::from_registry).
pub struct RegisteredEdge(pub fn() -> MigrationEdge);

inventory::collect!(RegisteredEdge);

/// Flat, explicit edge registration — the fallback surface for platforms
/// without linker-section support (where `inventory` doesn't work), or when
/// an explicit list is preferred. Grouping and ordering are still computed
/// by the graph builder; this list only enumerates which impls exist.
#[macro_export]
macro_rules! migrations {
    ( up: [ $($up:ty),* $(,)? ] $(, down: [ $($down:ty),* $(,)? ])? $(,)? ) => {{
        let mut edges: ::std::vec::Vec<$crate::edge::MigrationEdge> = ::std::vec::Vec::new();
        $( edges.push($crate::edge::MigrationEdge::forward::<$up>()); )*
        $($( edges.push($crate::edge::MigrationEdge::reverse::<$down>()); )*)?
        edges
    }};
}
