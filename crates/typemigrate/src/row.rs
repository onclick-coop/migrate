//! Row codecs: how version structs cross the database boundary — generic
//! over the [`Backend`], emitted by `#[derive(Table)]` as one impl whose
//! per-field bounds resolve through each backend's [`FromColumn`]/
//! [`ToColumn`] blanket.

use crate::backend::Backend;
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
