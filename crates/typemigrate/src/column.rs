//! Column marker types and join declarations.

use core::marker::PhantomData;

use crate::backend::pg::Postgres;
use crate::edge::StepContext;
use crate::error::MigrateError;
use crate::fetch::{
    GroupedStream, SingleStream, next_grouped, next_single, open_grouped, open_single,
};
use crate::row::FromRow;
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
/// the correct tables and force both sides to the same `SqlType`.
///
/// The join spec is also the *fetch strategy* — how `From` is streamed out of
/// the database is exactly determined by what the join declares: `()` streams
/// one cursor; `Eq<L, R>` opens two cursors ordered by the join key and zips
/// them as a merge-join, one group in memory at a time. (The `From` type
/// parameter is also what keeps these impls coherent: `JoinSpec<T>` for `()`
/// vs `JoinSpec<Grouped<..>>` for `Eq<..>` have disjoint `Self` types, so the
/// single-source impl can stay blanket.)
pub trait JoinSpec<From> {
    /// Client-side state of an open stream over `From`.
    type Stream;
    /// `(driver column, child column)` names; `None` for single sources.
    fn columns() -> Option<(&'static str, &'static str)>;
    /// Open the stream; `tag` uniquifies cursor names per edge.
    fn open(cx: &mut StepContext<'_, '_>, tag: &str) -> Result<Self::Stream, MigrateError>;
    /// Fetch the next batch of source units; empty means exhausted.
    fn next_chunk(
        stream: &mut Self::Stream,
        cx: &mut StepContext<'_, '_>,
    ) -> Result<Vec<From>, MigrateError>;
    /// Close the stream's cursors. Required before the swap: an open cursor
    /// pins its table, and `DROP TABLE` fails while pinned — even inside the
    /// same transaction.
    fn close(stream: Self::Stream, cx: &mut StepContext<'_, '_>) -> Result<(), MigrateError>;
}

impl<T: Table + FromRow<Postgres>> JoinSpec<T> for () {
    type Stream = SingleStream;
    fn columns() -> Option<(&'static str, &'static str)> {
        None
    }
    fn open(cx: &mut StepContext<'_, '_>, tag: &str) -> Result<Self::Stream, MigrateError> {
        open_single::<T>(cx, tag)
    }
    fn next_chunk(
        stream: &mut Self::Stream,
        cx: &mut StepContext<'_, '_>,
    ) -> Result<Vec<T>, MigrateError> {
        next_single::<T>(stream, cx)
    }
    fn close(stream: Self::Stream, cx: &mut StepContext<'_, '_>) -> Result<(), MigrateError> {
        stream.close(cx)
    }
}

impl<A, B, L, R> JoinSpec<Grouped<A, B>> for Eq<L, R>
where
    A: Table + FromRow<Postgres>,
    B: Table + FromRow<Postgres>,
    L: Column<Table = A> + Unique,
    R: Column<Table = B, SqlType = L::SqlType>,
    L::SqlType: Ord + Clone + crate::row::FromColumn<Postgres>,
{
    type Stream = GroupedStream<L::SqlType, A, B>;
    fn columns() -> Option<(&'static str, &'static str)> {
        Some((L::NAME, R::NAME))
    }
    fn open(cx: &mut StepContext<'_, '_>, tag: &str) -> Result<Self::Stream, MigrateError> {
        open_grouped::<L::SqlType, A, B>(cx, tag, L::NAME, R::NAME)
    }
    fn next_chunk(
        stream: &mut Self::Stream,
        cx: &mut StepContext<'_, '_>,
    ) -> Result<Vec<Grouped<A, B>>, MigrateError> {
        next_grouped(stream, cx, L::NAME, R::NAME)
    }
    fn close(stream: Self::Stream, cx: &mut StepContext<'_, '_>) -> Result<(), MigrateError> {
        stream.close(cx)
    }
}

/// The FK-backed join: the driver must be the parent's KEY (not just any
/// unique column — the FOREIGN KEY references the key, so
/// orphan-impossibility only holds against it), and the child column must
/// carry [`References`] evidence. Orphans encountered anyway (constraint
/// missing: schema drift) are a runtime error, never a delivered group.
impl<A, B, L, R> JoinSpec<GroupedFk<A, B>> for Eq<L, R>
where
    A: Table + FromRow<Postgres> + crate::table::Keyed<Key = L>,
    B: Table + FromRow<Postgres>,
    L: Column<Table = A>,
    R: Column<Table = B, SqlType = L::SqlType> + References<A>,
    L::SqlType: Ord + Clone + crate::row::FromColumn<Postgres>,
{
    type Stream = GroupedStream<L::SqlType, A, B>;
    fn columns() -> Option<(&'static str, &'static str)> {
        Some((L::NAME, R::NAME))
    }
    fn open(cx: &mut StepContext<'_, '_>, tag: &str) -> Result<Self::Stream, MigrateError> {
        open_grouped::<L::SqlType, A, B>(cx, tag, L::NAME, R::NAME)
    }
    fn next_chunk(
        stream: &mut Self::Stream,
        cx: &mut StepContext<'_, '_>,
    ) -> Result<Vec<GroupedFk<A, B>>, MigrateError> {
        let groups = next_grouped(stream, cx, L::NAME, R::NAME)?;
        let mut out = Vec::with_capacity(groups.len());
        for group in groups {
            match group {
                Grouped::Matched(parent, children) => out.push(GroupedFk(parent, children)),
                Grouped::Orphans(_) => {
                    return Err(MigrateError::new(format!(
                        "orphan child rows in \"{}\" despite a declared FOREIGN KEY into \
                         \"{}\" — the constraint is missing or disabled (schema drift?)",
                        B::NAME,
                        A::NAME
                    )));
                }
            }
        }
        Ok(out)
    }
    fn close(stream: Self::Stream, cx: &mut StepContext<'_, '_>) -> Result<(), MigrateError> {
        stream.close(cx)
    }
}
