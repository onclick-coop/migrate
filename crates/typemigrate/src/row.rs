//! Row codecs: how version structs cross the database boundary — generic
//! over the [`Backend`], emitted by `#[derive(Table)]` as one impl whose
//! per-field bounds resolve through each backend's [`FromColumn`]/
//! [`ToColumn`] blanket.

use crate::backend::Backend;
use crate::column::{Column, ColumnSet};
use crate::error::MigrateError;
use crate::table::Table;

/// Decode one field from a backend row, by column name.
pub trait FromColumn<B: Backend>: Sized {
    fn from_column(row: &B::Row<'_>, name: &str) -> Result<Self, MigrateError>;
}

/// Encode one field into a backend's row writer.
pub trait ToColumn<B: Backend> {
    fn to_column<'s>(&'s self, writer: &mut B::RowWriter<'s>) -> Result<(), MigrateError>;
}

/// Decode a whole version struct from a backend row, by column name.
pub trait FromRow<B: Backend>: Sized {
    fn from_row(row: &B::Row<'_>) -> Result<Self, MigrateError>;
}

/// Encode a whole version struct, in `schema()` column order.
pub trait ToRow<B: Backend>: Table {
    fn bind_row<'s>(&'s self, writer: &mut B::RowWriter<'s>) -> Result<(), MigrateError>;
}

/// Decode a [`ColumnSet`]'s value out of a backend row — the runtime half
/// of a join key. Emitted per marker by `#[derive(Table)]` as one impl
/// generic over every backend (the `FromRow` pattern); tuples compose
/// componentwise via the generic impls below. No blanket over
/// `C: Column` — the same coherence wall as `ColumnSet` itself.
pub trait KeyDecode<B: Backend>: ColumnSet {
    fn decode_key(row: &B::Row<'_>) -> Result<Self::SqlType, MigrateError>;
}

macro_rules! key_decode_tuples {
    ($( ($($c:ident),+) ),+ $(,)?) => {$(
        impl<B: Backend, C1: Column, $($c: Column<Table = C1::Table>),+> KeyDecode<B>
            for (C1, $($c),+)
        where
            (C1, $($c),+): ColumnSet<SqlType = (C1::SqlType, $($c::SqlType),+)>,
            C1::SqlType: FromColumn<B>,
            $($c::SqlType: FromColumn<B>,)+
        {
            fn decode_key(row: &B::Row<'_>) -> Result<Self::SqlType, MigrateError> {
                Ok((
                    C1::SqlType::from_column(row, C1::NAME)?,
                    $($c::SqlType::from_column(row, $c::NAME)?),+
                ))
            }
        }
    )+};
}
key_decode_tuples!((C2), (C2, C3), (C2, C3, C4));
