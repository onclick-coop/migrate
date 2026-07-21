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

/// One or more columns of one table, as a unit: a single marker, or a tuple
/// of markers `(a, b)` for composite keys and joins. `SqlType` is the tuple
/// of field types, so requiring two `ColumnSet`s to agree on it checks
/// arity AND per-position types simultaneously.
///
/// Singles are emitted per marker by `#[derive(Table)]`; tuples come from
/// the generic impls below. There is deliberately NO blanket
/// `impl<C: Column> ColumnSet for C` — coherence must assume a downstream
/// crate could implement `Column` for a tuple, so a blanket would conflict
/// with the tuple impls (the recurring conservative-overlap wall; the
/// derive-emits-per-marker pattern sidesteps it).
///
/// Composite components must be [`NonNull`]: keys are NOT NULL by
/// definition, and it collapses the backends' keyset pagination to a
/// single phase (row-value comparison against NULL never matches — the
/// nullable single-column case already needs a two-phase walk, and N
/// nullable components would go combinatorial).
pub trait ColumnSet {
    type Table: Table;
    type SqlType;
    const COLUMNS: &'static [&'static str];
}

/// Positive evidence that a field type has no NULL wire state (everything
/// but `Option<T>`). A marker rather than a negative bound, because
/// negative bounds don't exist; custom raw types opt in by implementing it.
pub trait NonNull {}
impl NonNull for bool {}
impl NonNull for i32 {}
impl NonNull for i64 {}
impl NonNull for f64 {}
impl NonNull for String {}

macro_rules! column_set_tuples {
    ($( ($($c:ident),+) ),+ $(,)?) => {$(
        impl<C1: Column, $($c: Column<Table = C1::Table>),+> ColumnSet for (C1, $($c),+)
        where
            C1::SqlType: NonNull,
            $($c::SqlType: NonNull,)+
        {
            type Table = C1::Table;
            type SqlType = (C1::SqlType, $($c::SqlType),+);
            const COLUMNS: &'static [&'static str] = &[C1::NAME, $($c::NAME),+];
        }
    )+};
}
column_set_tuples!((C2), (C2, C3), (C2, C3, C4));

/// The witness that a table enforces uniqueness over a column set: the
/// composite `#[key]` and `#[unique_index]` both emit it, and a manual
/// `TableIndexes` impl writes it beside its `IndexDef::unique` entry
/// (whose bound requires it). ONE witness trait, deliberately: `Unique`
/// for a tuple is granted by exactly one blanket rule below, and two
/// rules over the same tuple `Self` would be E0119 regardless of their
/// where-clauses (the conservative-overlap wall).
pub trait UniqueColumns<S: ColumnSet<Table = Self>>: Table {}

/// A marker TUPLE is unique iff its table witnesses it via
/// [`UniqueColumns`]. This rule lives here because the derive cannot emit
/// `Unique` for a tuple downstream: tuples are ALWAYS foreign under the
/// orphan rules (E0117), regardless of their components. Inverting the
/// dependency — the table-level declaration GRANTS the tuple its
/// uniqueness — is also exactly what PRIMARY KEY / UNIQUE INDEX mean.
macro_rules! unique_columns_tuple {
    ($( ($($c:ident),+) ),+ $(,)?) => {$(
        impl<C1: Column, $($c: Column<Table = C1::Table>),+> Unique for (C1, $($c),+)
        where
            (C1, $($c),+): ColumnSet<Table = C1::Table>,
            C1::Table: UniqueColumns<(C1, $($c),+)>,
        {
        }
    )+};
}
unique_columns_tuple!((C2), (C2, C3), (C2, C3, C4));

/// Compile-time evidence that a [`ColumnSet`]'s values are unique, emitted
/// by `#[derive(Table)]` for `#[key]` and `#[unique]` fields (the same
/// tokens that put PRIMARY KEY / UNIQUE in the DDL — the type-level promise
/// and the database constraint share one source, so they can't drift apart
/// in code; only a hand-created table missing its constraint can break it,
/// which the runtime duplicate-driver check still catches as a backstop).
/// A composite `#[key]` emits this for the marker TUPLE and deliberately
/// not for its columns — neither column is unique alone, and false
/// per-column evidence would silently break merge-join group boundaries.
/// `#[unique]` requires a non-Option field: Postgres UNIQUE permits
/// duplicate NULLs, which would hollow the evidence.
pub trait Unique: ColumnSet {}

/// Compile-time evidence that a column is a FOREIGN KEY into `Parent`'s
/// key, emitted by `#[references(Parent)]` — the same token that puts the
/// `REFERENCES` constraint in the DDL, so the type-level promise and the
/// database's continuous enforcement share one source. Consumed by the
/// [`GroupedFk`] join shape, where it makes the orphan arm statically
/// unnecessary.
pub trait References<Parent: crate::table::Keyed>: Column {}

/// Equijoin between a driver [`ColumnSet`] `L` and a child `ColumnSet` `R`
/// — single markers or tuples of markers (`Eq<(pa, pb), (ca, cb)>` joins on
/// two column pairs). The driver side must be [`Unique`]: duplicate driver
/// keys make group semantics ambiguous (children can't be split), so joins
/// on a non-unique driver are rejected at compile time — for a composite
/// driver, the tuple must be the declared `#[key]`.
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
    /// `(driver columns, child columns)` names; `None` for single sources.
    fn columns() -> Option<(&'static [&'static str], &'static [&'static str])>;
}

impl<T: Table> JoinSpec<T> for () {
    fn columns() -> Option<(&'static [&'static str], &'static [&'static str])> {
        None
    }
}

impl<A, B, L, R> JoinSpec<Grouped<A, B>> for Eq<L, R>
where
    A: Table,
    B: Table,
    L: ColumnSet<Table = A> + Unique,
    R: ColumnSet<Table = B, SqlType = L::SqlType>,
{
    fn columns() -> Option<(&'static [&'static str], &'static [&'static str])> {
        Some((L::COLUMNS, R::COLUMNS))
    }
}

/// The FK-backed join: the driver must be the parent's KEY (not just any
/// unique column — the FOREIGN KEY references the key, so
/// orphan-impossibility only holds against it), and the child column must
/// carry [`References`] evidence. Single-column keys only for now:
/// composite FKs need a table-level constraint surface in `Schema` (queued
/// with composite `#[references]`).
impl<A, B, L, R> JoinSpec<GroupedFk<A, B>> for Eq<L, R>
where
    A: Table + crate::table::Keyed<Key = L>,
    B: Table,
    L: Column<Table = A> + ColumnSet<Table = A>,
    R: Column<Table = B, SqlType = <L as Column>::SqlType> + References<A> + ColumnSet<Table = B>,
{
    fn columns() -> Option<(&'static [&'static str], &'static [&'static str])> {
        Some((<L as ColumnSet>::COLUMNS, <R as ColumnSet>::COLUMNS))
    }
}
