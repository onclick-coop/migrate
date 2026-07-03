//! Column marker types and join declarations.

use core::marker::PhantomData;

use crate::source::Grouped;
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

/// Equijoin between a driver column `L` and a child column `R`.
/// (Composite keys as column tuples: anticipated, not v1.)
pub struct Eq<L, R>(PhantomData<(L, R)>);

/// Join declaration for a `Migrate::From` source: `()` for single sources,
/// [`Eq`] for `Grouped` sources. The bounds tie the columns to the correct
/// tables and force both sides to the same `SqlType`.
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
    L: Column<Table = A>,
    R: Column<Table = B, SqlType = L::SqlType>,
{
    fn columns() -> Option<(&'static str, &'static str)> {
        Some((L::NAME, R::NAME))
    }
}
