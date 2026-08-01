//! The [`Database`] type: one nameable identity tying together everything
//! that was previously associated only by convention — the backend, the
//! declared frontier, the migration set, and the ledger prefix. The
//! invariant this promotes to the type level is *identity*: nothing stopped
//! you running graph A against database B's ledger before; a
//! [`Migrator<D>`] has no graph, frontier, or prefix parameters to
//! cross-wire, and multiple databases in one application are distinct,
//! non-mixable types (down to the connection type when their backends
//! differ).
//!
//! The migration set is a TYPE-LEVEL list — [`Up<M>`]/[`Down<M>`] markers
//! in tuples, nestable for scale beyond one tuple's arity:
//!
//! ```ignore
//! struct AppDb;
//! impl Database for AppDb {
//!     type Backend = Sqlite;
//!     type Tables = (UserV4, Address);
//!     type Migrations = (Up<UserV2>, Up<UserV3>, Up<UserV4>, Down<UserV1>);
//! }
//! ```
//!
//! Explicit lists are the stable-Rust answer to the enumeration wall (impls
//! cannot be reflected over), and lifting the manifest from an expression
//! to a type buys the crown jewel: [`Database::VALID`], a const mirror of
//! the full graph validation PLUS the frontier-equals-heads check,
//! referenced by `Migrator::new` — so compile-time validation is no longer
//! an optional macro invocation the user must remember (the old
//! `migrations![]`/`const_migrations!`/`const_frontier!` surfaces were
//! removed as redundant once this landed). Const panics are literal-only,
//! so the runtime validator in `Migrator::new` remains the diagnostic
//! authority; `VALID` is the unskippable tripwire.

use core::marker::PhantomData;

use crate::backend::Backend;
use crate::const_validate::{ConstEdge, check_heads, validate};
use crate::edge::MigrationEdge;
use crate::error::MigrateError;
use crate::fetch::Fetch;
use crate::frontier::Frontier;
use crate::graph::MigrationGraph;
use crate::ledger::DEFAULT_PREFIX;
use crate::migrate::{Migrate, MigrateDown};
use crate::row::{FromColumn, ToRow};
use crate::runner::{DownPlan, DownTo, Runner, SyncPlan, SyncReport, Target};
use crate::source::{Source, TableRef, table_ref};
use crate::table::Table;

/// Fixed capacity of the const edge mirror — arrays in const evaluation
/// need a static size (`generic_const_exprs` would lift this). Exceeding it
/// is a compile-time panic, not a silent truncation.
pub const MAX_CONST_EDGES: usize = 256;

const DUMMY_EDGE: ConstEdge = ConstEdge {
    from: &[],
    to: TableRef {
        table: "",
        version: "",
    },
    to_generation: 0,
    from_min_generation: 0,
    from_max_generation: 0,
    reverse: false,
};

/// A forward migration in a [`Database::Migrations`] list.
pub struct Up<M>(PhantomData<M>);
/// A reverse migration in a [`Database::Migrations`] list.
pub struct Down<M>(PhantomData<M>);

/// A type-level migration manifest: `Up<M>`/`Down<M>` markers, tuples of
/// lists (nestable, so scale past one tuple's arity by grouping), or `()`.
/// Carries the runtime edges AND their const mirror for [`Database::VALID`].
pub trait MigrationList {
    const COUNT: usize;
    /// `COUNT` real edges, dummy-padded to the fixed capacity.
    const EDGES: [ConstEdge; MAX_CONST_EDGES];
    fn edges(out: &mut Vec<MigrationEdge>);

    /// The runtime edges, for building a [`MigrationGraph`] directly
    /// (without a [`Database`] — e.g. per-test graphs). This replaced the
    /// old `migrations![]` expression macro: one manifest representation.
    fn to_edges() -> Vec<MigrationEdge> {
        let mut out = Vec::new();
        Self::edges(&mut out);
        out
    }
}

const fn single_edge(edge: ConstEdge) -> [ConstEdge; MAX_CONST_EDGES] {
    let mut out = [DUMMY_EDGE; MAX_CONST_EDGES];
    out[0] = edge;
    out
}

const fn merge_edges(
    mut acc: [ConstEdge; MAX_CONST_EDGES],
    acc_count: usize,
    next: &[ConstEdge; MAX_CONST_EDGES],
    next_count: usize,
) -> [ConstEdge; MAX_CONST_EDGES] {
    assert!(
        acc_count + next_count <= MAX_CONST_EDGES,
        "a Database's migration list exceeds MAX_CONST_EDGES (256)"
    );
    let mut i = 0;
    while i < next_count {
        acc[acc_count + i] = next[i];
        i += 1;
    }
    acc
}

impl MigrationList for () {
    const COUNT: usize = 0;
    const EDGES: [ConstEdge; MAX_CONST_EDGES] = [DUMMY_EDGE; MAX_CONST_EDGES];
    fn edges(_out: &mut Vec<MigrationEdge>) {}
}

impl<M> MigrationList for Up<M>
where
    M: Migrate
        + ToRow<crate::backend::pg::Postgres>
        + ToRow<crate::backend::sqlite::Sqlite>
        + ToRow<crate::backend::d1::D1>,
    M::On: Fetch<crate::backend::pg::Postgres, M::From>
        + Fetch<crate::backend::sqlite::Sqlite, M::From>
        + Fetch<crate::backend::d1::D1, M::From>,
{
    const COUNT: usize = 1;
    const EDGES: [ConstEdge; MAX_CONST_EDGES] = single_edge(ConstEdge {
        from: <M::From as Source>::TABLES,
        to: table_ref::<M>(),
        to_generation: <M as Table>::GENERATION,
        from_min_generation: <M::From as Source>::MIN_GENERATION,
        from_max_generation: <M::From as Source>::MAX_GENERATION,
        reverse: false,
    });
    fn edges(out: &mut Vec<MigrationEdge>) {
        out.push(MigrationEdge::forward::<M>());
    }
}

impl<M> MigrationList for Down<M>
where
    M: MigrateDown
        + ToRow<crate::backend::pg::Postgres>
        + ToRow<crate::backend::sqlite::Sqlite>
        + ToRow<crate::backend::d1::D1>,
    M::On: Fetch<crate::backend::pg::Postgres, M::From>
        + Fetch<crate::backend::sqlite::Sqlite, M::From>
        + Fetch<crate::backend::d1::D1, M::From>,
{
    const COUNT: usize = 1;
    const EDGES: [ConstEdge; MAX_CONST_EDGES] = single_edge(ConstEdge {
        from: <M::From as Source>::TABLES,
        to: table_ref::<M>(),
        to_generation: <M as Table>::GENERATION,
        from_min_generation: <M::From as Source>::MIN_GENERATION,
        from_max_generation: <M::From as Source>::MAX_GENERATION,
        reverse: true,
    });
    fn edges(out: &mut Vec<MigrationEdge>) {
        out.push(MigrationEdge::reverse::<M>());
    }
}

macro_rules! impl_migration_list_tuple {
    ($($l:ident),+) => {
        impl<$($l: MigrationList),+> MigrationList for ($($l,)+) {
            const COUNT: usize = 0 $(+ $l::COUNT)+;
            const EDGES: [ConstEdge; MAX_CONST_EDGES] = {
                let out = [DUMMY_EDGE; MAX_CONST_EDGES];
                let count = 0;
                $(
                    let out = merge_edges(out, count, &$l::EDGES, $l::COUNT);
                    let count = count + $l::COUNT;
                )+
                let _ = count;
                out
            };
            fn edges(out: &mut Vec<MigrationEdge>) {
                $( $l::edges(out); )+
            }
        }
    };
}

impl_migration_list_tuple!(A);
impl_migration_list_tuple!(A, B);
impl_migration_list_tuple!(A, B, C);
impl_migration_list_tuple!(A, B, C, D);
impl_migration_list_tuple!(A, B, C, D, E);
impl_migration_list_tuple!(A, B, C, D, E, F);
impl_migration_list_tuple!(A, B, C, D, E, F, G);
impl_migration_list_tuple!(A, B, C, D, E, F, G, H);
impl_migration_list_tuple!(A, B, C, D, E, F, G, H, I);
impl_migration_list_tuple!(A, B, C, D, E, F, G, H, I, J);
impl_migration_list_tuple!(A, B, C, D, E, F, G, H, I, J, K);
impl_migration_list_tuple!(A, B, C, D, E, F, G, H, I, J, K, L);

/// One database: its backend, its declared frontier, its migrations, its
/// ledger. Implement it on a zero-sized marker per database; an application
/// with several databases has several markers, and their [`Migrator`]s
/// cannot be cross-wired.
pub trait Database: Sized + 'static {
    type Backend: Backend;
    /// The app-visible frontier (the gateway aliases) — must equal the
    /// graph's heads, checked in [`Database::VALID`] and at `Migrator::new`.
    type Tables: Frontier;
    /// The type-level migration manifest.
    type Migrations: MigrationList;
    const LEDGER_PREFIX: &'static str = DEFAULT_PREFIX;

    /// Full graph validation + frontier-equals-heads, in const evaluation.
    /// Referenced by [`Migrator::new`], so it CANNOT be skipped: an invalid
    /// database fails to compile wherever a migrator for it is built. (The
    /// runtime validator still runs there too — const panic messages are
    /// literal-only and cannot name culprits.)
    const VALID: () = {
        let (edges, _) = Self::Migrations::EDGES.split_at(Self::Migrations::COUNT);
        validate::<{ 3 * MAX_CONST_EDGES + 1 }>(edges);
        check_heads(edges, Self::Tables::TABLES, Self::Tables::GENERATIONS);
    };
}

/// The runner for one [`Database`]: graph, frontier, and ledger prefix all
/// come from `D` — the methods have nothing left to cross-wire.
pub struct Migrator<'a, D: Database> {
    runner: Runner<'a, D::Backend>,
    graph: MigrationGraph,
    _db: PhantomData<D>,
}

impl<'a, D: Database> Migrator<'a, D>
where
    String: FromColumn<D::Backend>,
    i64: FromColumn<D::Backend>,
{
    /// Build the migrator: forces [`Database::VALID`] (compile-time), then
    /// builds and validates the graph (runtime, with real diagnostics) and
    /// checks the declared frontier against its heads.
    pub fn new(conn: &'a mut <D::Backend as Backend>::Conn) -> Result<Self, MigrateError> {
        const { D::VALID };
        let mut edges = Vec::new();
        D::Migrations::edges(&mut edges);
        // Seeding roots from the declaration is what makes a ZERO-migration
        // schema (`type Migrations = ()`) first-class: its roots are live
        // heads by position (generation 1), and genesis can create them
        // from the declared schemas.
        let graph = MigrationGraph::with_frontier::<D::Tables>(edges)
            .map_err(|e| MigrateError::new(e.to_string()))?;
        graph
            .check_frontier::<D::Tables>()
            .map_err(|e| MigrateError::new(e.to_string()))?;
        Ok(Self {
            runner: Runner::with_ledger_prefix(conn, D::LEDGER_PREFIX),
            graph,
            _db: PhantomData,
        })
    }

    pub fn graph(&self) -> &MigrationGraph {
        &self.graph
    }

    /// Everything pending, in derived order. See [`Runner::up`].
    pub fn up(&mut self) -> Result<usize, MigrateError> {
        self.runner.up(&self.graph)
    }

    /// The runtime frontier leg: `D::Tables` vs the live database.
    pub fn check_frontier(&mut self) -> Result<(), MigrateError> {
        self.runner.check_frontier::<D::Tables>()
    }

    pub fn frontier(&mut self) -> Result<std::collections::HashMap<String, String>, MigrateError> {
        self.runner.frontier()
    }

    pub fn check_drift(&mut self) -> Result<Vec<String>, MigrateError> {
        self.runner.check_drift(&self.graph)
    }

    pub fn ensure_ledger(&mut self) -> Result<(), MigrateError> {
        self.runner.ensure_ledger()
    }

    pub fn plan_down(&mut self, to: DownTo) -> Result<DownPlan, MigrateError> {
        self.runner.plan_down(&self.graph, to)
    }

    pub fn run_down(&mut self, plan: &DownPlan) -> Result<usize, MigrateError> {
        self.runner.run_down(&self.graph, plan)
    }

    /// Plan a sync to exactly `D::Tables` — the declared frontier wearing
    /// its sync hat (deploying an old commit and syncing to ITS declaration
    /// is rollback).
    pub fn plan_sync_to_declared(&mut self) -> Result<SyncPlan, MigrateError> {
        self.runner
            .plan_sync(&self.graph, &Target::exactly::<D::Tables>())
    }

    pub fn plan_sync(&mut self, target: &Target) -> Result<SyncPlan, MigrateError> {
        self.runner.plan_sync(&self.graph, target)
    }

    pub fn run_sync(&mut self, plan: &SyncPlan) -> Result<SyncReport, MigrateError> {
        self.runner.run_sync(&self.graph, plan)
    }
}
