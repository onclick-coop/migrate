//! # typemigrate
//!
//! Type-safe Postgres migrations: table definitions are versioned Rust
//! structs, a migration is a trait impl on the destination struct
//! transforming rows in arbitrary Rust, and *all* orchestration — step
//! grouping, ordering, table creates/drops, reversibility — is derived from
//! the 2-colored graph of trait impls, never declared.
//!
//! The pieces, in the order you meet them:
//!
//! - [`Table`] (via `#[derive(Table)]`): a versioned struct — schema, row
//!   codecs, and column marker types in one item. `#[root]` marks chain
//!   roots; `#[version(id)]` pins ledger identity across renames.
//! - [`Migrate`] / [`MigrateDown`]: one impl = one graph edge; the trait
//!   chosen *is* the edge color. Bodies are pure per-row (or per-group)
//!   functions — unit-testable without a database. Cardinality via return
//!   type: `Self`, `Option<Self>`, `Vec<Self>`, `Result<_, MigrateError>`.
//! - [`Grouped`]: the total group join for fan-in/fan-out — a streaming
//!   merge-join whose exhaustive match makes any data loss a written line.
//! - `#[migration]` + [`MigrationGraph::from_registry`], or the explicit
//!   `Database` type-level manifest + [`Database::VALID`] (the full rule set
//!   at `cargo check`).
//! - [`Runner`]: `up`, and declarative sync via [`Target`] (pins /
//!   `exactly::<F>()`) with inspectable plans; append-only ledger;
//!   per-table frontier vector.
//! - The frontier config: one `pub use` block that gates app code (compile
//!   time), asserts against graph heads ([`Database::VALID`] /
//!   [`MigrationGraph::check_frontier`]) and the live database
//!   ([`Runner::check_frontier`]), and drives sync
//!   ([`Target::exactly`]).
//!
//! See README.md for a quickstart, `examples/playground.rs` for a guided
//! tour, and PLAN.md for the complete design record (every decision,
//! rejected alternative, and open question).

pub mod backend;
pub mod column;
pub mod const_validate;
pub mod database;
pub mod edge;
pub mod entity;
pub mod error;
pub mod fetch;
pub mod frontier;
pub mod graph;
pub mod ledger;
pub mod migrate;
pub mod row;
pub mod rows;
pub mod runner;
pub mod source;
pub mod table;

/// Re-exported so `#[migration]`-expanded `submit!`s resolve without users
/// depending on `inventory` directly.
pub use inventory;
/// Re-exported for derive-generated code and user row codecs.
pub use postgres;
/// Re-exported for user code targeting the SQLite backend.
pub use rusqlite;

pub use backend::d1::{D1, D1Client};
pub use backend::pg::Postgres;
pub use backend::sqlite::Sqlite;
pub use backend::{Arg, Backend, ScanKey};
pub use column::{Column, ColumnSet, Eq, JoinSpec, NonNull, References, Unique, UniqueColumns};
pub use database::{Database, Down, MigrationList, Migrator, Up};
pub use edge::{EdgeColor, MigrationEdge, RegisteredEdge, RunFn, shadow_name};
pub use entity::{Entity, Id};
pub use error::MigrateError;
pub use fetch::Fetch;
pub use frontier::Frontier;
pub use graph::{GraphError, MigrationGraph, Step, StepId};
pub use migrate::{Migrate, MigrateDown};
pub use row::{FromColumn, FromRow, KeyDecode, ToColumn, ToRow};
pub use rows::IntoRows;
pub use runner::{
    D1Runner, DownPlan, DownTo, PgRunner, PlannedDown, PlannedUp, Runner, SqliteRunner, SyncPlan,
    SyncReport, Target,
};
pub use source::{Grouped, GroupedFk, Source, TableRef, table_ref};
pub use table::{
    AsSqlKind, ColumnDef, ColumnDefault, Generation, IndexDef, Json, Keyed, Origin, Produced, Root,
    Schema, SqlKind, SqlValue, Table, TableIndexes,
};
pub use table::{IsRoot, OriginSelect};

#[cfg(feature = "derive")]
pub use typemigrate_derive::{Table, migration};
