//! Streaming fetch machinery behind [`Fetch`]: backend scans, chunked so
//! reads interleave with shadow-table inserts inside the one step
//! transaction. Memory is O(chunk + one group), never O(table).

use std::collections::VecDeque;

use crate::backend::{Backend, ScanKey};
use crate::column::{Column, ColumnSet, Eq, JoinSpec, References, Unique};
use crate::error::MigrateError;
use crate::row::{FromRow, KeyDecode};
use crate::source::{Grouped, GroupedFk};
use crate::table::{Keyed, SqlKind, Table};

const GROUP_CHUNK: usize = 256;

/// How a `Migrate::From` source is streamed out of a backend — the runtime
/// half of a join declaration. [`JoinSpec`] (backend-free, bounded on
/// `Migrate::On`) carries the compile-time evidence; `Fetch` carries the
/// streaming. One blanket impl per join shape, generic over every backend
/// via the scan primitives.
pub trait Fetch<B: Backend, From>: JoinSpec<From> {
    /// Client-side state of an open stream over `From`.
    type Stream;
    /// Open the stream; `tag` uniquifies scan names per edge.
    fn open(cx: &mut B::Cx<'_>, tag: &str) -> Result<Self::Stream, MigrateError>;
    /// Fetch the next batch of source units; empty means exhausted.
    fn next_chunk(stream: &mut Self::Stream, cx: &mut B::Cx<'_>)
    -> Result<Vec<From>, MigrateError>;
    /// Close the stream's scans. Required before the swap where the backend
    /// pins scanned tables (Postgres: an open cursor blocks `DROP TABLE`).
    fn close(stream: Self::Stream, cx: &mut B::Cx<'_>) -> Result<(), MigrateError>;
}

fn scan_key<T: Table>(columns: &'static [&'static str]) -> ScanKey {
    let schema = T::schema();
    ScanKey {
        columns: columns
            .iter()
            .map(|&name| {
                let is_text = schema
                    .columns
                    .iter()
                    .any(|c| c.name == name && c.kind == SqlKind::Text);
                (name, is_text)
            })
            .collect(),
    }
}

/// Open scan over a single source table.
pub struct SingleStream<B: Backend> {
    scan: B::Scan,
}

impl<B: Backend, T: Table + FromRow<B>> Fetch<B, T> for () {
    type Stream = SingleStream<B>;
    fn open(cx: &mut B::Cx<'_>, tag: &str) -> Result<Self::Stream, MigrateError> {
        Ok(SingleStream {
            scan: B::open_scan(cx, T::NAME, None, tag)?,
        })
    }
    fn next_chunk(stream: &mut Self::Stream, cx: &mut B::Cx<'_>) -> Result<Vec<T>, MigrateError> {
        let mut out = Vec::new();
        B::scan_chunk(cx, &mut stream.scan, &mut |row| {
            out.push(T::from_row(row)?);
            Ok(())
        })?;
        Ok(out)
    }
    fn close(stream: Self::Stream, cx: &mut B::Cx<'_>) -> Result<(), MigrateError> {
        B::close_scan(cx, stream.scan)
    }
}

/// Client-side state of a streaming merge-join over two key-ordered scans.
/// The buffers hold at most one fetch chunk plus the group being assembled.
pub struct GroupedStream<B: Backend, K, A, C> {
    scan_a: B::Scan,
    scan_b: B::Scan,
    buf_a: VecDeque<(K, A)>,
    buf_b: VecDeque<(K, C)>,
    a_done: bool,
    b_done: bool,
}

fn open_grouped<B, K, A, C>(
    cx: &mut B::Cx<'_>,
    tag: &str,
    left: &'static [&'static str],
    right: &'static [&'static str],
) -> Result<GroupedStream<B, K, A, C>, MigrateError>
where
    B: Backend,
    A: Table,
    C: Table,
{
    Ok(GroupedStream {
        scan_a: B::open_scan(cx, A::NAME, Some(&scan_key::<A>(left)), &format!("{tag}_a"))?,
        scan_b: B::open_scan(
            cx,
            C::NAME,
            Some(&scan_key::<C>(right)),
            &format!("{tag}_b"),
        )?,
        buf_a: VecDeque::new(),
        buf_b: VecDeque::new(),
        a_done: false,
        b_done: false,
    })
}

fn close_grouped<B: Backend, K, A, C>(
    stream: GroupedStream<B, K, A, C>,
    cx: &mut B::Cx<'_>,
) -> Result<(), MigrateError> {
    B::close_scan(cx, stream.scan_a)?;
    B::close_scan(cx, stream.scan_b)?;
    Ok(())
}

/// Produce the next batch of total-join groups. Both scans are ordered by
/// the join key, so this is a textbook merge: the smaller key on the child
/// side is an orphan group; otherwise the driver row takes every child with
/// its key. A group larger than one fetch chunk just keeps refilling — the
/// documented memory bound is O(largest single group).
///
/// NULL keys: `Option<K>` keys compare `None == None`, so rows with NULL keys
/// form one group (GROUP BY semantics), unlike a SQL join where NULL matches
/// nothing. Grouping — not joining — is the declared semantic of `Grouped`.
fn next_grouped<B, L, R, A, C>(
    stream: &mut GroupedStream<B, L::SqlType, A, C>,
    cx: &mut B::Cx<'_>,
) -> Result<Vec<Grouped<A, C>>, MigrateError>
where
    B: Backend,
    L: KeyDecode<B>,
    R: KeyDecode<B> + ColumnSet<SqlType = L::SqlType>,
    L::SqlType: Ord + Clone,
    A: Table + FromRow<B>,
    C: Table + FromRow<B>,
{
    let mut groups = Vec::new();
    while groups.len() < GROUP_CHUNK {
        refill::<B, L, A>(
            cx,
            &mut stream.scan_a,
            &mut stream.buf_a,
            &mut stream.a_done,
        )?;
        refill::<B, R, C>(
            cx,
            &mut stream.scan_b,
            &mut stream.buf_b,
            &mut stream.b_done,
        )?;
        let a_key = stream.buf_a.front().map(|(k, _)| k.clone());
        let b_key = stream.buf_b.front().map(|(k, _)| k.clone());
        match (a_key, b_key) {
            (None, None) => break,
            (a_key, Some(bk)) if a_key.as_ref().is_none_or(|ak| bk < *ak) => {
                let orphans = take_matching::<B, R, C>(
                    cx,
                    &mut stream.scan_b,
                    &mut stream.buf_b,
                    &mut stream.b_done,
                    &bk,
                )?;
                groups.push(Grouped::Orphans(orphans));
            }
            (Some(ak), _) => {
                let (_, driver) = stream.buf_a.pop_front().expect("peeked above");
                refill::<B, L, A>(
                    cx,
                    &mut stream.scan_a,
                    &mut stream.buf_a,
                    &mut stream.a_done,
                )?;
                if stream.buf_a.front().is_some_and(|(k, _)| *k == ak) {
                    // Should be impossible: Eq requires the driver column set
                    // to be Unique, whose DDL constraint the DB enforces.
                    // Hitting this means the physical table drifted from its
                    // version struct (e.g. hand-created without the PK).
                    return Err(MigrateError::new(format!(
                        "duplicate driver join key in \"{}\" ({}) — the column set is \
                         declared unique but the table's constraint is missing (schema drift?)",
                        A::NAME,
                        L::COLUMNS.join(", ")
                    )));
                }
                let children = take_matching::<B, R, C>(
                    cx,
                    &mut stream.scan_b,
                    &mut stream.buf_b,
                    &mut stream.b_done,
                    &ak,
                )?;
                groups.push(Grouped::Matched(driver, children));
            }
            (None, Some(_)) => unreachable!("covered by the orphan arm's guard"),
        }
    }
    Ok(groups)
}

fn refill<B, S, T>(
    cx: &mut B::Cx<'_>,
    scan: &mut B::Scan,
    buf: &mut VecDeque<(S::SqlType, T)>,
    done: &mut bool,
) -> Result<(), MigrateError>
where
    B: Backend,
    S: KeyDecode<B>,
    T: FromRow<B>,
{
    if *done || !buf.is_empty() {
        return Ok(());
    }
    let delivered = B::scan_chunk(cx, scan, &mut |row| {
        let key = S::decode_key(row)?;
        buf.push_back((key, T::from_row(row)?));
        Ok(())
    })?;
    if delivered == 0 {
        *done = true;
    }
    Ok(())
}

/// Drain every buffered row whose key equals `key`, refilling across fetch
/// boundaries so a group may span any number of chunks.
fn take_matching<B, S, T>(
    cx: &mut B::Cx<'_>,
    scan: &mut B::Scan,
    buf: &mut VecDeque<(S::SqlType, T)>,
    done: &mut bool,
    key: &S::SqlType,
) -> Result<Vec<T>, MigrateError>
where
    B: Backend,
    S: KeyDecode<B>,
    S::SqlType: Ord,
    T: FromRow<B>,
{
    let mut out = Vec::new();
    loop {
        while let Some((k, _)) = buf.front() {
            if k == key {
                let (_, value) = buf.pop_front().expect("peeked above");
                out.push(value);
            } else {
                return Ok(out);
            }
        }
        refill::<B, S, T>(cx, scan, buf, done)?;
        if buf.is_empty() {
            return Ok(out);
        }
    }
}

impl<B, A, C, L, R> Fetch<B, Grouped<A, C>> for Eq<L, R>
where
    B: Backend,
    A: Table + FromRow<B>,
    C: Table + FromRow<B>,
    L: ColumnSet<Table = A> + Unique + KeyDecode<B>,
    R: ColumnSet<Table = C, SqlType = L::SqlType> + KeyDecode<B>,
    L::SqlType: Ord + Clone,
{
    type Stream = GroupedStream<B, L::SqlType, A, C>;
    fn open(cx: &mut B::Cx<'_>, tag: &str) -> Result<Self::Stream, MigrateError> {
        open_grouped::<B, L::SqlType, A, C>(cx, tag, L::COLUMNS, R::COLUMNS)
    }
    fn next_chunk(
        stream: &mut Self::Stream,
        cx: &mut B::Cx<'_>,
    ) -> Result<Vec<Grouped<A, C>>, MigrateError> {
        next_grouped::<B, L, R, A, C>(stream, cx)
    }
    fn close(stream: Self::Stream, cx: &mut B::Cx<'_>) -> Result<(), MigrateError> {
        close_grouped(stream, cx)
    }
}

/// The FK-backed join: orphans encountered despite the declared constraint
/// (missing or disabled: schema drift) are a runtime error, never a
/// delivered group.
impl<B, A, C, L, R> Fetch<B, GroupedFk<A, C>> for Eq<L, R>
where
    B: Backend,
    A: Table + FromRow<B> + Keyed<Key = L>,
    C: Table + FromRow<B>,
    L: Column<Table = A> + KeyDecode<B> + ColumnSet<Table = A>,
    R: Column<Table = C, SqlType = <L as Column>::SqlType>
        + References<A>
        + KeyDecode<B>
        + ColumnSet<Table = C, SqlType = <L as ColumnSet>::SqlType>,
    <L as ColumnSet>::SqlType: Ord + Clone,
{
    type Stream = GroupedStream<B, <L as ColumnSet>::SqlType, A, C>;
    fn open(cx: &mut B::Cx<'_>, tag: &str) -> Result<Self::Stream, MigrateError> {
        open_grouped::<B, <L as ColumnSet>::SqlType, A, C>(
            cx,
            tag,
            <L as ColumnSet>::COLUMNS,
            <R as ColumnSet>::COLUMNS,
        )
    }
    fn next_chunk(
        stream: &mut Self::Stream,
        cx: &mut B::Cx<'_>,
    ) -> Result<Vec<GroupedFk<A, C>>, MigrateError> {
        let groups = next_grouped::<B, L, R, A, C>(stream, cx)?;
        let mut out = Vec::with_capacity(groups.len());
        for group in groups {
            match group {
                Grouped::Matched(parent, children) => out.push(GroupedFk(parent, children)),
                Grouped::Orphans(_) => {
                    return Err(MigrateError::new(format!(
                        "orphan child rows in \"{}\" despite a declared FOREIGN KEY into \
                         \"{}\" — the constraint is missing or disabled (schema drift?)",
                        C::NAME,
                        A::NAME
                    )));
                }
            }
        }
        Ok(out)
    }
    fn close(stream: Self::Stream, cx: &mut B::Cx<'_>) -> Result<(), MigrateError> {
        close_grouped(stream, cx)
    }
}
