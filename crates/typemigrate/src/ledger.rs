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
         \x20   run_id     BIGINT NOT NULL,\n\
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
    /// Which runner invocation applied this row (per-invocation counter) —
    /// deploy boundaries for `DownTo::LastRun`.
    pub run_id: i64,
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

/// Stable step identity: hash of (sorted from versions, sorted target
/// versions). Persisted in the ledger, so it must be stable across processes,
/// platforms, and Rust releases — hence hand-rolled FNV-1a 64 rather than
/// std's `DefaultHasher` (whose output is deliberately unstable).
pub fn step_id(from_versions: &[&str], target_versions: &[&str]) -> StepId {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    fn eat(mut hash: u64, bytes: &[u8]) -> u64 {
        const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
        hash
    }

    let mut from = from_versions.to_vec();
    from.sort_unstable();
    let mut targets = target_versions.to_vec();
    targets.sort_unstable();

    let mut hash = FNV_OFFSET;
    for v in from {
        hash = eat(hash, v.as_bytes());
        hash = eat(hash, &[0x1f]); // unit separator: ("ab","c") != ("a","bc")
    }
    hash = eat(hash, &[0x1e]); // record separator between from and targets
    for v in targets {
        hash = eat(hash, v.as_bytes());
        hash = eat(hash, &[0x1f]);
    }
    StepId(format!("{hash:016x}"))
}
