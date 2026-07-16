//! Column marker types and join declarations.

use core::marker::PhantomData;

use crate::edge::StepContext;
use crate::error::MigrateError;
use crate::fetch::{
    GroupedStream, SingleStream, next_grouped, next_single, open_grouped, open_single,
};
use crate::row::FromRow;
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

/// Compile-time evidence that a column's values are unique, emitted by
/// `#[derive(Table)]` for `#[key]` fields (the same attribute that puts
/// `PRIMARY KEY` in the DDL — the type-level promise and the database
/// constraint share one source, so they can't drift apart in code; only a
/// hand-created table missing its constraint can break it, which the
/// runtime duplicate-driver check still catches as a backstop).
// TODO(post-v1): `#[unique]` fields could also emit this + a UNIQUE
// constraint, but Postgres UNIQUE permits duplicate NULLs by default —
// needs the non-null / NULLS NOT DISTINCT design first.
pub trait Unique: Column {}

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

impl<T: Table + FromRow> JoinSpec<T> for () {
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
    A: Table + FromRow,
    B: Table + FromRow,
    L: Column<Table = A> + Unique,
    R: Column<Table = B, SqlType = L::SqlType>,
    L::SqlType: Ord + Clone + for<'a> postgres::types::FromSql<'a>,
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
