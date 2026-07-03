//! Row codecs: how version structs move across the database boundary.
//! Emitted by `#[derive(Table)]` alongside the `Table` impl.

use postgres::types::ToSql;

use crate::error::MigrateError;
use crate::table::Table;

/// Decode one database row into a version struct, by column name.
pub trait FromRow: Sized {
    fn from_row(row: &postgres::Row) -> Result<Self, MigrateError>;
}

/// Encode a version struct as SQL parameters, in `schema()` column order.
pub trait ToRow: Table {
    fn values(&self) -> Vec<&(dyn ToSql + Sync)>;
}
