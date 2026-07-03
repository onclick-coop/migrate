//! # typemigrate
//!
//! Type-safe database migrations: table definitions are versioned Rust
//! structs, a migration is a trait impl on the destination struct
//! transforming rows in arbitrary Rust, and *all* orchestration — step
//! grouping, ordering, table creates/drops, reversibility — is derived from
//! the 2-colored graph of trait impls, never declared.
//!
//! See PLAN.md at the repository root for the full settled design.

pub mod column;
pub mod edge;
pub mod error;
pub mod graph;
pub mod ledger;
pub mod migrate;
pub mod rows;
pub mod runner;
pub mod source;
pub mod table;

pub use column::{Column, Eq, JoinSpec};
pub use edge::{EdgeColor, MigrationEdge, RunFn, StepContext};
pub use error::MigrateError;
pub use graph::{GraphError, MigrationGraph, Step, StepId};
pub use migrate::{Migrate, MigrateDown};
pub use rows::IntoRows;
pub use source::{Grouped, Source, TableRef, table_ref};
pub use table::{AsSqlKind, ColumnDef, Json, Schema, SqlKind, Table};

#[cfg(feature = "derive")]
pub use typemigrate_derive::{Table, migration};
