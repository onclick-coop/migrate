//! Column marker types and join declarations.

use core::marker::PhantomData;

use crate::source::{Grouped, GroupedFk};
use crate::table::Table;

/// Zero-sized marker for one column of one version struct, emitted by
/// `#[derive(Table)]` into a module named after the struct (e.g.
/// `country::id`). Join keys are declared in terms of these markers so that a
/// typo'd column or a type mismatch is a compile error, and so the runner can
/// push `ORDER BY <column>` down to Postgres (which an opaque Rust closure
/// would make impossible).
pub trait Column {
    type Table: Table;
    /// Rust type of the field; both sides of a join must agree on it.
    type SqlType;
    const NAME: &'static str;
}

/// Compile-time evidence that a column's values are unique, emitted by
/// `#[derive(Table)]` for `#[key]` and `#[unique]` fields (the same tokens
/// that put PRIMARY KEY / UNIQUE in the DDL — the type-level promise and
/// the database constraint share one source, so they can't drift apart in
/// code; only a hand-created table missing its constraint can break it,
/// which the runtime duplicate-driver check still catches as a backstop).
/// `#[unique]` requires a non-Option field: Postgres UNIQUE permits
/// duplicate NULLs, which would hollow the evidence.
pub trait Unique: Column {}

/// Compile-time evidence that a column is a FOREIGN KEY into `Parent`'s
/// key, emitted by `#[references(Parent)]` — the same token that puts the
/// `REFERENCES` constraint in the DDL, so the type-level promise and the
/// database's continuous enforcement share one source. Consumed by the
/// [`GroupedFk`] join shape, where it makes the orphan arm statically
/// unnecessary.
pub trait References<Parent: crate::table::Keyed>: Column {}

/// Equijoin between a driver column `L` and a child column `R`. The driver
/// side must be [`Unique`]: duplicate driver keys make group semantics
/// ambiguous (children can't be split), so joins on a non-unique driver
/// column are rejected at compile time.
/// (Composite keys as column tuples: anticipated, not v1.)
pub struct Eq<L, R>(PhantomData<(L, R)>);

/// Join declaration for a `Migrate::From` source: `()` for single sources,
/// [`Eq`](struct@Eq) for `Grouped` sources. The bounds tie the columns to
/// the correct tables and force both sides to the same `SqlType` — this
/// trait is the *compile-time* half of a join, bounded on `Migrate::On` so a
/// bad join is rejected at the `Migrate` impl. The runtime half (how `From`
/// streams out of a backend) is [`Fetch`](crate::fetch::Fetch), whose
/// blanket impls mirror the shapes declared here. (The `From` type parameter
/// keeps these impls coherent: `JoinSpec<T>` for `()` vs
/// `JoinSpec<Grouped<..>>` for `Eq<..>` have disjoint `Self` types, so the
/// single-source impl can stay blanket.)
pub trait JoinSpec<From> {
    /// `(driver column, child column)` names; `None` for single sources.
    fn columns() -> Option<(&'static str, &'static str)>;
}

impl<T: Table> JoinSpec<T> for () {
    fn columns() -> Option<(&'static str, &'static str)> {
        None
    }
}

impl<A, B, L, R> JoinSpec<Grouped<A, B>> for Eq<L, R>
where
    A: Table,
    B: Table,
    L: Column<Table = A> + Unique,
    R: Column<Table = B, SqlType = L::SqlType>,
{
    fn columns() -> Option<(&'static str, &'static str)> {
        Some((L::NAME, R::NAME))
    }
}

/// The FK-backed join: the driver must be the parent's KEY (not just any
/// unique column — the FOREIGN KEY references the key, so
/// orphan-impossibility only holds against it), and the child column must
/// carry [`References`] evidence.
impl<A, B, L, R> JoinSpec<GroupedFk<A, B>> for Eq<L, R>
where
    A: Table + crate::table::Keyed<Key = L>,
    B: Table,
    L: Column<Table = A>,
    R: Column<Table = B, SqlType = L::SqlType> + References<A>,
{
    fn columns() -> Option<(&'static str, &'static str)> {
        Some((L::NAME, R::NAME))
    }
}
