//! Streaming fetch machinery behind [`JoinSpec`](crate::JoinSpec): server-side
//! cursors, chunked so reads interleave with shadow-table inserts on the one
//! connection. Memory is O(chunk + one group), never O(table).

use std::collections::VecDeque;

use crate::backend::pg::Postgres;
use crate::edge::StepContext;
use crate::error::MigrateError;
use crate::row::{FromColumn, FromRow};
use crate::source::Grouped;
use crate::table::{SqlKind, Table};

const FETCH_CHUNK: usize = 1024;
const GROUP_CHUNK: usize = 256;

/// Open cursor over a single source table.
pub struct SingleStream {
    cursor: String,
}

impl SingleStream {
    pub fn close(self, cx: &mut StepContext<'_, '_>) -> Result<(), MigrateError> {
        cx.txn.execute(&format!("CLOSE \"{}\"", self.cursor), &[])?;
        Ok(())
    }
}

pub fn open_single<T: Table>(
    cx: &mut StepContext<'_, '_>,
    tag: &str,
) -> Result<SingleStream, MigrateError> {
    // A cursor inside the step's transaction reads one consistent snapshot
    // and streams without OFFSET re-scans (subsumes keyset pagination).
    cx.txn.execute(
        &format!("DECLARE \"{tag}\" CURSOR FOR SELECT * FROM \"{}\"", T::NAME),
        &[],
    )?;
    Ok(SingleStream {
        cursor: tag.to_string(),
    })
}

pub fn next_single<T: Table + FromRow<Postgres>>(
    stream: &SingleStream,
    cx: &mut StepContext<'_, '_>,
) -> Result<Vec<T>, MigrateError> {
    let rows = cx.txn.query(
        &format!("FETCH FORWARD {FETCH_CHUNK} FROM \"{}\"", stream.cursor),
        &[],
    )?;
    rows.iter().map(|row| T::from_row(row)).collect()
}

/// Client-side state of a streaming merge-join over two key-ordered cursors.
/// The buffers hold at most one fetch chunk plus the group being assembled.
pub struct GroupedStream<K, A, B> {
    cursor_a: String,
    cursor_b: String,
    buf_a: VecDeque<(K, A)>,
    buf_b: VecDeque<(K, B)>,
    a_done: bool,
    b_done: bool,
}

impl<K, A, B> GroupedStream<K, A, B> {
    pub fn close(self, cx: &mut StepContext<'_, '_>) -> Result<(), MigrateError> {
        cx.txn
            .execute(&format!("CLOSE \"{}\"", self.cursor_a), &[])?;
        cx.txn
            .execute(&format!("CLOSE \"{}\"", self.cursor_b), &[])?;
        Ok(())
    }
}

/// `ORDER BY` clause matching Rust-side `Ord` on the decoded key:
/// - `NULLS FIRST`, because `Option`'s `Ord` puts `None` first;
/// - `COLLATE "C"` for text keys, because the merge compares `String`s by
///   bytes — locale collation on the SQL side would disagree and silently
///   break group boundaries.
fn order_clause<T: Table>(column: &str) -> String {
    let is_text = T::schema()
        .columns
        .iter()
        .any(|c| c.name == column && c.kind == SqlKind::Text);
    if is_text {
        format!("\"{column}\" COLLATE \"C\" ASC NULLS FIRST")
    } else {
        format!("\"{column}\" ASC NULLS FIRST")
    }
}

pub fn open_grouped<K, A: Table, B: Table>(
    cx: &mut StepContext<'_, '_>,
    tag: &str,
    left_col: &str,
    right_col: &str,
) -> Result<GroupedStream<K, A, B>, MigrateError> {
    let cursor_a = format!("{tag}_a");
    let cursor_b = format!("{tag}_b");
    cx.txn.execute(
        &format!(
            "DECLARE \"{cursor_a}\" CURSOR FOR SELECT * FROM \"{}\" ORDER BY {}",
            A::NAME,
            order_clause::<A>(left_col)
        ),
        &[],
    )?;
    cx.txn.execute(
        &format!(
            "DECLARE \"{cursor_b}\" CURSOR FOR SELECT * FROM \"{}\" ORDER BY {}",
            B::NAME,
            order_clause::<B>(right_col)
        ),
        &[],
    )?;
    Ok(GroupedStream {
        cursor_a,
        cursor_b,
        buf_a: VecDeque::new(),
        buf_b: VecDeque::new(),
        a_done: false,
        b_done: false,
    })
}

/// Produce the next batch of total-join groups. Both cursors are ordered by
/// the join key, so this is a textbook merge: the smaller key on the child
/// side is an orphan group; otherwise the driver row takes every child with
/// its key. A group larger than one fetch chunk just keeps refilling — the
/// documented memory bound is O(largest single group).
///
/// NULL keys: `Option<K>` keys compare `None == None`, so rows with NULL keys
/// form one group (GROUP BY semantics), unlike a SQL join where NULL matches
/// nothing. Grouping — not joining — is the declared semantic of `Grouped`.
pub fn next_grouped<K, A, B>(
    stream: &mut GroupedStream<K, A, B>,
    cx: &mut StepContext<'_, '_>,
    left_col: &str,
    right_col: &str,
) -> Result<Vec<Grouped<A, B>>, MigrateError>
where
    K: Ord + Clone + FromColumn<Postgres>,
    A: Table + FromRow<Postgres>,
    B: Table + FromRow<Postgres>,
{
    let mut groups = Vec::new();
    while groups.len() < GROUP_CHUNK {
        refill(
            cx,
            &stream.cursor_a,
            left_col,
            &mut stream.buf_a,
            &mut stream.a_done,
        )?;
        refill(
            cx,
            &stream.cursor_b,
            right_col,
            &mut stream.buf_b,
            &mut stream.b_done,
        )?;
        let a_key = stream.buf_a.front().map(|(k, _)| k.clone());
        let b_key = stream.buf_b.front().map(|(k, _)| k.clone());
        match (a_key, b_key) {
            (None, None) => break,
            (a_key, Some(bk)) if a_key.as_ref().is_none_or(|ak| bk < *ak) => {
                let orphans = take_matching(
                    cx,
                    &stream.cursor_b,
                    right_col,
                    &mut stream.buf_b,
                    &mut stream.b_done,
                    &bk,
                )?;
                groups.push(Grouped::Orphans(orphans));
            }
            (Some(ak), _) => {
                let (_, driver) = stream.buf_a.pop_front().expect("peeked above");
                refill(
                    cx,
                    &stream.cursor_a,
                    left_col,
                    &mut stream.buf_a,
                    &mut stream.a_done,
                )?;
                if stream.buf_a.front().is_some_and(|(k, _)| *k == ak) {
                    // Should be impossible: Eq requires the driver column to
                    // be Unique, whose DDL constraint the DB enforces. Hitting
                    // this means the physical table drifted from its version
                    // struct (e.g. hand-created without the PK constraint).
                    return Err(MigrateError::new(format!(
                        "duplicate driver join key in \"{}\".\"{left_col}\" — the column is \
                         declared unique but the table's constraint is missing (schema drift?)",
                        A::NAME
                    )));
                }
                let children = take_matching(
                    cx,
                    &stream.cursor_b,
                    right_col,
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

fn refill<K, T>(
    cx: &mut StepContext<'_, '_>,
    cursor: &str,
    key_col: &str,
    buf: &mut VecDeque<(K, T)>,
    done: &mut bool,
) -> Result<(), MigrateError>
where
    K: FromColumn<Postgres>,
    T: FromRow<Postgres>,
{
    if *done || !buf.is_empty() {
        return Ok(());
    }
    let rows = cx.txn.query(
        &format!("FETCH FORWARD {FETCH_CHUNK} FROM \"{cursor}\""),
        &[],
    )?;
    if rows.is_empty() {
        *done = true;
        return Ok(());
    }
    for row in &rows {
        let key: K = K::from_column(row, key_col)?;
        buf.push_back((key, T::from_row(row)?));
    }
    Ok(())
}

/// Drain every buffered row whose key equals `key`, refilling across fetch
/// boundaries so a group may span any number of chunks.
fn take_matching<K, T>(
    cx: &mut StepContext<'_, '_>,
    cursor: &str,
    key_col: &str,
    buf: &mut VecDeque<(K, T)>,
    done: &mut bool,
    key: &K,
) -> Result<Vec<T>, MigrateError>
where
    K: Ord + FromColumn<Postgres>,
    T: FromRow<Postgres>,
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
        refill(cx, cursor, key_col, buf, done)?;
        if buf.is_empty() {
            return Ok(out);
        }
    }
}
