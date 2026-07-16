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
pub mod const_validate;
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

/// Re-exported for derive-generated code and user row codecs.
pub use postgres;
/// Re-exported so `#[migration]`-expanded `submit!`s resolve without users
/// depending on `inventory` directly.
pub use inventory;

pub use column::{Column, Eq, JoinSpec, Unique};
pub use edge::{EdgeColor, MigrationEdge, RegisteredEdge, RunFn, StepContext, shadow_name};
pub use entity::{Entity, Id};
pub use error::MigrateError;
pub use frontier::Frontier;
pub use graph::{GraphError, MigrationGraph, Step, StepId};
pub use migrate::{Migrate, MigrateDown};
pub use row::{FromRow, ToRow};
pub use rows::IntoRows;
pub use runner::{
    DownPlan, DownTo, PlannedDown, PlannedUp, Runner, SyncPlan, SyncReport, Target,
};
pub use source::{Grouped, Source, TableRef, table_ref};
pub use table::{
    AsSqlKind, ColumnDef, Generation, Json, Keyed, Origin, Produced, Root, Schema, SqlKind, Table,
};

#[cfg(feature = "derive")]
pub use typemigrate_derive::{Table, migration};
