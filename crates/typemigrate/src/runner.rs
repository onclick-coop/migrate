//! The Postgres runner. Deliberately last in line: it only executes what the
//! graph derived. Scaffolded signatures only — lands after the graph core is
//! solid (PLAN.md).

use tokio_postgres::Client;

use crate::error::MigrateError;
use crate::graph::{MigrationGraph, Step};
use crate::ledger::DEFAULT_PREFIX;

/// Fixed key for `pg_advisory_lock`, held for the whole run so concurrent
/// instances cannot race the swap.
pub const ADVISORY_LOCK_KEY: i64 = 0x7479_7065_6d69_6772; // "typemigr"

pub struct Runner<'a> {
    pub client: &'a mut Client,
    pub ledger_prefix: String,
}

impl<'a> Runner<'a> {
    pub fn new(client: &'a mut Client) -> Self {
        Self { client, ledger_prefix: DEFAULT_PREFIX.to_string() }
    }

    /// Walk the forward DAG: advisory lock, ensure ledger tables, compute
    /// pending steps (steps whose `From` versions sit on the current
    /// frontier; fresh DB = empty ledger = replay everything from the genesis
    /// roots), run each in order.
    pub async fn up(&mut self, _graph: &MigrationGraph) -> Result<(), MigrateError> {
        // TODO(v1-runner)
        todo!("runner: up")
    }

    /// Walk down `steps` steps in reverse log order. Refuses to walk past a
    /// step with no (full) reverse coverage. A rollback APPENDS `down` rows
    /// to the log — history is never deleted.
    pub async fn down(&mut self, _graph: &MigrationGraph, _steps: usize) -> Result<(), MigrateError> {
        // TODO(v1-runner)
        todo!("runner: down")
    }

    /// One atomic step:
    /// 1. begin txn (Postgres transactional DDL)
    /// 2. `CREATE TABLE x__next` per target from the edge schemas
    /// 3. cursor over source(s) with keyset pagination by PK (never OFFSET),
    ///    decode, run `migrate` per row/group, `COPY` outputs into shadows
    /// 4. atomic swap: old tables aside, shadows into place, derived DROPs
    /// 5. ledger log + frontier update in the same txn; commit
    ///
    /// Crash recovery is deliberately dumb in v1: a crash leaves only orphan
    /// shadow tables (canonical data untouched) — drop shadows, restart the
    /// step. No mid-step keyset resume (for flat_map targets the shadow's max
    /// PK doesn't indicate source progress).
    #[allow(dead_code)] // scaffold: called by up/down once they're implemented
    async fn run_step(&mut self, _step: &Step) -> Result<(), MigrateError> {
        // TODO(v1-runner)
        todo!("runner: run_step")
    }
}
