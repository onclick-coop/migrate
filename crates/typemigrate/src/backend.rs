//! The backend seam: what a database backend must provide so that version
//! structs, codecs, and (eventually) the runner are written once,
//! backend-agnostically.
//!
//! Stage 1 of the multi-backend plan: the *codec* seam. The derive emits
//! `FromRow<B>`/`ToRow<B>` impls generic over any [`Backend`], whose
//! per-field bounds resolve through one blanket per backend
//! ([`FromColumn`]/[`ToColumn`](crate::row::ToColumn) over the backend's
//! native wire traits — `postgres::FromSql`/`ToSql` here). Adding a backend
//! means: implement [`Backend`], provide the two blankets, and give wire
//! impls to crate types (`Id`, `Json`) for that backend. No derive changes,
//! no user-code changes.
//!
//! Deliberately NOT in stage 1 (lands with the second backend, where the
//! right abstraction can be validated against real constraints): the
//! executor seam — transactions, streaming reads, bulk writes, ledger SQL
//! dialect, FK swap strategy. The runner remains Postgres-concrete until
//! then.

/// A database backend, from the row codecs' point of view.
pub trait Backend: Sized + 'static {
    /// The borrowed row handle rows are decoded from.
    type Row<'a>;
    /// The per-row collector rows are encoded into.
    type RowWriter<'s>;
}

/// The Postgres backend (the only one, until stage 2).
pub mod pg {
    use postgres::types::{FromSql, ToSql};

    use super::Backend;
    use crate::error::MigrateError;
    use crate::row::{FromColumn, ToColumn};

    pub struct Postgres;

    /// Collects one row's values as wire-format params (the exact shape
    /// binary `COPY` and prepared statements consume).
    #[derive(Default)]
    pub struct PgRowWriter<'s>(pub Vec<&'s (dyn ToSql + Sync)>);

    impl Backend for Postgres {
        // postgres::Row is owned; the GAT lifetime is simply unused here.
        type Row<'a> = postgres::Row;
        type RowWriter<'s> = PgRowWriter<'s>;
    }

    /// ONE blanket per backend, over the backend's native decode trait —
    /// competing generic blankets would overlap under intercrate coherence,
    /// so crate types (`Id`) participate via their own wire impls instead.
    impl<T: for<'a> FromSql<'a>> FromColumn<Postgres> for T {
        fn from_column(row: &postgres::Row, name: &str) -> Result<Self, MigrateError> {
            row.try_get(name).map_err(MigrateError::from)
        }
    }

    impl<T: ToSql + Sync> ToColumn<Postgres> for T {
        fn to_column<'s>(&'s self, writer: &mut PgRowWriter<'s>) -> Result<(), MigrateError> {
            writer.0.push(self);
            Ok(())
        }
    }
}
