//! Where migrated rows come from: a single version struct, or a total group
//! join of two.

use crate::table::{Schema, Table};

/// Static identity of a source/target table: (physical name, version id),
/// plus the version's generation — carried here so edge direction is a
/// function of the endpoints (see [`MigrationEdge::color`]) rather than a
/// stored fact that could disagree with them. Generation is itself a
/// function of the version, so it widens equality consistently; two refs
/// naming one version at different generations are a bug worth surfacing.
///
/// [`MigrationEdge::color`]: crate::MigrationEdge::color
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TableRef {
    pub table: &'static str,
    pub version: &'static str,
    pub generation: u32,
}

pub const fn table_ref<T: Table>() -> TableRef {
    TableRef {
        table: T::NAME,
        version: T::VERSION_ID,
        generation: T::GENERATION,
    }
}

/// Smallest generation among `tables` (the trait default for
/// [`Source::MIN_GENERATION`]).
pub(crate) const fn min_generation(tables: &[TableRef]) -> u32 {
    let mut min = u32::MAX;
    let mut i = 0;
    while i < tables.len() {
        if tables[i].generation < min {
            min = tables[i].generation;
        }
        i += 1;
    }
    min
}

/// Largest generation among `tables` (the trait default for
/// [`Source::MAX_GENERATION`]).
pub(crate) const fn max_generation(tables: &[TableRef]) -> u32 {
    let mut max = 0;
    let mut i = 0;
    while i < tables.len() {
        if tables[i].generation > max {
            max = tables[i].generation;
        }
        i += 1;
    }
    max
}

/// A `Migrate::From` source. Implemented for each version struct by
/// `#[derive(Table)]` (deliberately per-type, not blanket — see the coherence
/// notes in PLAN.md), and for [`Grouped`] joins of two version structs. Each
/// table it reports becomes one in-edge in the migration graph.
pub trait Source {
    /// This source's tables, as a const — usable in const evaluation (the
    /// `Database::VALID` checks) as well as at runtime via [`Source::tables`].
    const TABLES: &'static [TableRef];
    /// Smallest [`Table::GENERATION`] among this source's tables. The
    /// generation witness asserts a reverse migration's target is below it.
    /// Defaulted as a fold over [`Source::TABLES`], so it cannot disagree
    /// with them.
    const MIN_GENERATION: u32 = min_generation(Self::TABLES);
    /// Largest [`Table::GENERATION`] among this source's tables. The
    /// generation witness asserts a forward migration's target is above it.
    /// Defaulted as a fold over [`Source::TABLES`].
    const MAX_GENERATION: u32 = max_generation(Self::TABLES);

    fn tables() -> Vec<TableRef> {
        Self::TABLES.to_vec()
    }
    /// Schema constructor per table, parallel to [`Source::tables`]. Needed
    /// because genesis roots are never edge *targets*, so this is the only
    /// path by which the runner can learn a root's DDL.
    fn schemas() -> Vec<fn() -> Schema>;
}

/// Total group join of a driver `A` and its children `B`, delivered one group
/// per `migrate` call. This is the *only* grouped shape: every row of both
/// tables reaches developer code, so the runner has no loss policy — join
/// "kinds" are match arms, and any data loss is an explicit line of code.
///
/// - full outer join: handle both arms productively
/// - left join: `Orphans(_) => None`
/// - "orphans are impossible (FK)": `Orphans(b) => Err(MigrateError::new(..))`
///
/// The join key is declared on the `Migrate` impl as
/// `type On = Eq<a::col, b::col>` — a column, never a closure, because the
/// streaming merge-join pushes `ORDER BY <key>` to Postgres and holds only
/// one group in memory at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Grouped<A, B> {
    /// An `A` row with its matching children (possibly zero).
    Matched(A, Vec<B>),
    /// `B` rows whose key matched no `A` row. Always non-empty — the
    /// impossible `(no driver, no children)` state is unrepresentable.
    Orphans(Vec<B>),
}

/// The FK-backed group join: like [`Grouped`], but orphans are *statically
/// impossible* — the child column carries [`References`] evidence, emitted
/// by `#[references(Parent)]` alongside the FOREIGN KEY constraint the
/// database enforces continuously. No match, no orphan arm: the `Unique`
/// playbook applied to referential integrity. (If the constraint is missing
/// — schema drift — the merge-join errors at runtime rather than delivering
/// an impossible group.)
///
/// [`References`]: crate::column::References
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupedFk<A, B>(pub A, pub Vec<B>);

impl<A: Table, B: Table> Source for GroupedFk<A, B> {
    const TABLES: &'static [TableRef] = &[table_ref::<A>(), table_ref::<B>()];

    fn schemas() -> Vec<fn() -> Schema> {
        vec![A::schema, B::schema]
    }
}

impl<A: Table, B: Table> Source for Grouped<A, B> {
    const TABLES: &'static [TableRef] = &[table_ref::<A>(), table_ref::<B>()];

    fn schemas() -> Vec<fn() -> Schema> {
        vec![A::schema, B::schema]
    }
}
