//! The ledger: claimed metadata tables (prefix configurable). The append-only
//! log is the source of truth — a rollback APPENDS a `down` row, never
//! deletes history. The frontier is materialized state (one current version
//! per table), updated inside the swap transaction so it cannot drift.

use std::time::SystemTime;

use crate::graph::StepId;

pub const DEFAULT_PREFIX: &str = "_typemigrate";

pub fn log_ddl(prefix: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {prefix}_log (\n\
         \x20   seq        BIGSERIAL PRIMARY KEY,\n\
         \x20   step_id    TEXT NOT NULL,\n\
         \x20   direction  TEXT NOT NULL,\n\
         \x20   edges      JSONB NOT NULL,\n\
         \x20   code_hash  TEXT NOT NULL,\n\
         \x20   status     TEXT NOT NULL,\n\
         \x20   started_at TIMESTAMPTZ,\n\
         \x20   finished_at TIMESTAMPTZ\n\
         )"
    )
}

pub fn frontier_ddl(prefix: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {prefix}_frontier (\n\
         \x20   table_name TEXT PRIMARY KEY,\n\
         \x20   version    TEXT NOT NULL\n\
         )"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    Running,
    Applied,
    Failed,
}

impl StepStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Applied => "applied",
            Self::Failed => "failed",
        }
    }
}

/// One row of `<prefix>_log`.
#[derive(Debug, Clone)]
pub struct LogRow {
    pub seq: i64,
    pub step_id: StepId,
    pub direction: Direction,
    /// JSON description of the step's edges.
    pub edges: String,
    /// Hash of the migration bodies at application time. NOT part of step
    /// identity: if it differs later, warn about drift — never re-run.
    pub code_hash: String,
    pub status: StepStatus,
    pub started_at: Option<SystemTime>,
    pub finished_at: Option<SystemTime>,
}

/// One row of `<prefix>_frontier`: the current version-struct node for a
/// physical table. DB state is the full frontier *vector* — there is no
/// scalar DB version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontierRow {
    pub table_name: String,
    pub version: String,
}

/// Stable step identity: hash of (from versions, sorted target versions).
pub fn step_id(_from_versions: &[&str], _target_versions: &[&str]) -> StepId {
    // TODO(v1): pick a stable hash (std's DefaultHasher is not stable across
    // releases, so it cannot be persisted in the ledger).
    todo!("stable step-id hash")
}
