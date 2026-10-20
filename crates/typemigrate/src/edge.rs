//! Type-erased migration edges: the registration currency between trait
//! impls and the graph builder, and the per-edge execution glue.

use crate::backend::Backend;
use crate::backend::d1::D1;
use crate::backend::pg::Postgres;
use crate::backend::sqlite::Sqlite;
use crate::column::JoinSpec;
use crate::error::MigrateError;
use crate::fetch::Fetch;
use crate::migrate::{Migrate, MigrateDown};
use crate::row::ToRow;
use crate::rows::IntoRows;
use crate::source::{Source, TableRef, table_ref};
use crate::table::{Schema, Table};

/// An edge's direction, DERIVED from its endpoints' generations (see
/// [`MigrationEdge::color`]) — never stored. The generation witnesses are
/// strict and exhaustive, so `sign(gen(to) − max gen(from))` determines the
/// color; a stored field could only agree or be a bug.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EdgeColor {
    Forward,
    Reverse,
}

/// Suffix convention for a step's shadow tables.
pub fn shadow_name(table: &str) -> String {
    format!("{table}__next")
}

/// The per-backend entry point of a type-erased edge: sources are read from
/// their canonical tables, outputs written to the target's shadow table —
/// the swap happens after all edges of the step ran, inside the same step
/// transaction the `Cx` belongs to.
pub type RunFn<B> = fn(&mut <B as Backend>::Cx<'_>) -> Result<(), MigrateError>;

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
    /// Target schema, for deriving `CREATE TABLE <name>__next`.
    pub schema: fn() -> Schema,
    /// One monomorphized run fn per backend; [`Backend::edge_run`] selects.
    /// Unconditional until the wasm transport forces feature-gating.
    pub run_pg: RunFn<Postgres>,
    pub run_sqlite: RunFn<Sqlite>,
    pub run_d1: RunFn<D1>,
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
    /// The edge's direction, derived from the generation grading: strictly
    /// above every source is [`Forward`], strictly below every source is
    /// [`Reverse`]. `None` means the edge is not strictly graded (equal or
    /// straddling generations, or no sources at all) — unconstructible
    /// through [`forward`]/[`reverse`] (the witnesses are strict), so only
    /// hand-built edges can hit it; the graph rejects them.
    ///
    /// [`Forward`]: EdgeColor::Forward
    /// [`Reverse`]: EdgeColor::Reverse
    /// [`forward`]: MigrationEdge::forward
    /// [`reverse`]: MigrationEdge::reverse
    pub fn color(&self) -> Option<EdgeColor> {
        let generations = self.from.iter().map(|f| f.generation);
        let (min, max) = (generations.clone().min()?, generations.max()?);
        if self.to.generation > max {
            Some(EdgeColor::Forward)
        } else if self.to.generation < min {
            Some(EdgeColor::Reverse)
        } else {
            None
        }
    }

    pub fn forward<M>() -> Self
    where
        M: Migrate + ToRow<Postgres> + ToRow<Sqlite> + ToRow<D1>,
        M::On: Fetch<Postgres, M::From> + Fetch<Sqlite, M::From> + Fetch<D1, M::From>,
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
            schema: M::schema,
            run_pg: run_edge::<Postgres, M, ForwardBody>,
            run_sqlite: run_edge::<Sqlite, M, ForwardBody>,
            run_d1: run_edge::<D1, M, ForwardBody>,
            type_name: core::any::type_name::<M>(),
            code_hash: "",
        }
    }

    pub fn reverse<M>() -> Self
    where
        M: MigrateDown + ToRow<Postgres> + ToRow<Sqlite> + ToRow<D1>,
        M::On: Fetch<Postgres, M::From> + Fetch<Sqlite, M::From> + Fetch<D1, M::From>,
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
            schema: M::schema,
            run_pg: run_edge::<Postgres, M, ReverseBody>,
            run_sqlite: run_edge::<Sqlite, M, ReverseBody>,
            run_d1: run_edge::<D1, M, ReverseBody>,
            type_name: core::any::type_name::<M>(),
            code_hash: "",
        }
    }
}

/// Selects which trait's `migrate` body an erased edge runs. `Migrate` and
/// `MigrateDown` are distinct traits (that's what makes edge color
/// type-derived), so the shared streaming loop is generic over this hook.
trait EdgeBody<M: Table> {
    type From: Source;
    type On: JoinSpec<Self::From>;
    fn transform(unit: Self::From) -> Result<Vec<M>, MigrateError>;
}

struct ForwardBody;
impl<M: Migrate> EdgeBody<M> for ForwardBody {
    type From = M::From;
    type On = M::On;
    fn transform(unit: M::From) -> Result<Vec<M>, MigrateError> {
        M::migrate(unit).into_rows()
    }
}

struct ReverseBody;
impl<M: MigrateDown> EdgeBody<M> for ReverseBody {
    type From = M::From;
    type On = M::On;
    fn transform(unit: M::From) -> Result<Vec<M>, MigrateError> {
        M::migrate_down(unit).into_rows()
    }
}

/// The streaming loop shared by every edge on every backend: scan a chunk
/// out of the source(s), `migrate` per unit (pure, no connection needed),
/// bulk-write the outputs into the target's shadow table, repeat. Memory
/// stays O(chunk x fan-out). The write strategy is the backend's
/// ([`Backend::write_chunk`]): binary `COPY` on Postgres (measured ~28x over
/// per-row INSERT, see bulk_throughput_against_postgres), cached prepared
/// INSERTs on SQLite (in-process — there is no round trip to batch away).
fn run_edge<B, M, Body>(cx: &mut B::Cx<'_>) -> Result<(), MigrateError>
where
    B: Backend,
    M: Table + ToRow<B>,
    Body: EdgeBody<M>,
    Body::On: Fetch<B, Body::From>,
{
    let schema = M::schema();
    let shadow = shadow_name(schema.table);
    let tag = format!("tm_cursor_{}", M::VERSION_ID);
    let mut stream = <Body::On as Fetch<B, Body::From>>::open(cx, &tag)?;
    loop {
        let chunk = <Body::On as Fetch<B, Body::From>>::next_chunk(&mut stream, cx)?;
        if chunk.is_empty() {
            break;
        }
        let mut outs: Vec<M> = Vec::new();
        for unit in chunk {
            outs.extend(Body::transform(unit)?);
        }
        B::write_chunk(cx, &schema, &shadow, &outs)?;
    }
    // Scans must be closed before the step's swap where the backend pins
    // scanned tables (Postgres: an open cursor blocks DROP TABLE, even
    // within the owning transaction).
    <Body::On as Fetch<B, Body::From>>::close(stream, cx)?;
    Ok(())
}

/// One `#[migration]`-registered impl: a factory rather than the edge itself,
/// because `inventory` submissions must be const-constructible (a fn pointer
/// is; a `MigrationEdge` with its `Vec`s is not). Collected by
/// [`MigrationGraph::from_registry`](crate::MigrationGraph::from_registry).
pub struct RegisteredEdge(pub fn() -> MigrationEdge);

inventory::collect!(RegisteredEdge);
