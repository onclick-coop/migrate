//! Type-erased migration edges: the registration currency between trait
//! impls and the graph builder.

use crate::error::MigrateError;
use crate::migrate::{Migrate, MigrateDown};
use crate::source::{Source, TableRef, table_ref};
use crate::table::Schema;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeColor {
    Forward,
    Reverse,
}

/// Handle through which a type-erased edge runs against the database.
// TODO(v1-runner): source cursor(s), row decoding, and the COPY sink for the
// shadow table(s) live here.
pub struct StepContext {}

pub type RunFn = fn(&mut StepContext) -> Result<(), MigrateError>;

/// One `Migrate`/`MigrateDown` impl, type-erased. `from` has one entry per
/// source table (two for a `Grouped` join — multiple in-edges in the graph).
/// Registration is flat and per-impl; step grouping is computed by the graph
/// builder, never declared.
#[derive(Debug, Clone)]
pub struct MigrationEdge {
    pub from: Vec<TableRef>,
    pub to: TableRef,
    pub color: EdgeColor,
    /// Target schema, for deriving `CREATE TABLE x__next`.
    pub schema: fn() -> Schema,
    pub run: RunFn,
}

impl MigrationEdge {
    pub fn forward<M: Migrate>() -> Self {
        Self {
            from: <M::From as Source>::tables(),
            to: table_ref::<M>(),
            color: EdgeColor::Forward,
            schema: M::schema,
            run: run_forward::<M>,
        }
    }

    pub fn reverse<M: MigrateDown>() -> Self {
        Self {
            from: <M::From as Source>::tables(),
            to: table_ref::<M>(),
            color: EdgeColor::Reverse,
            schema: M::schema,
            run: run_reverse::<M>,
        }
    }
}

fn run_forward<M: Migrate>(_cx: &mut StepContext) -> Result<(), MigrateError> {
    // TODO(v1-runner): decode rows/groups of M::From from the cursor(s), call
    // M::migrate per row, normalize via IntoRows, feed the COPY sink.
    todo!("runner wiring for forward edges")
}

fn run_reverse<M: MigrateDown>(_cx: &mut StepContext) -> Result<(), MigrateError> {
    // TODO(v1-runner): as run_forward, but over the reverse impl.
    todo!("runner wiring for reverse edges")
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
