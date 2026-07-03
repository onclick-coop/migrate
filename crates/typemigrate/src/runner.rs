//! The Postgres runner: executes what the graph derived, one atomic step per
//! transaction. Synchronous (`postgres`, the blocking wrapper over
//! tokio-postgres) — migrations are a batch job; async buys nothing and
//! would infect the type-erased `RunFn` signatures.

use std::collections::HashMap;

use postgres::Client;

use crate::edge::{StepContext, shadow_name};
use crate::error::MigrateError;
use crate::graph::{MigrationGraph, Step};
use crate::ledger::{DEFAULT_PREFIX, frontier_ddl, log_ddl};

/// Fixed key for `pg_advisory_lock`, held for the whole run so concurrent
/// instances cannot race the swap.
pub const ADVISORY_LOCK_KEY: i64 = 0x7479_7065_6d69_6772; // "typemigr"

pub struct Runner<'a> {
    client: &'a mut Client,
    ledger_prefix: String,
}

impl<'a> Runner<'a> {
    pub fn new(client: &'a mut Client) -> Self {
        Self { client, ledger_prefix: DEFAULT_PREFIX.to_string() }
    }

    pub fn with_ledger_prefix(client: &'a mut Client, prefix: impl Into<String>) -> Self {
        Self { client, ledger_prefix: prefix.into() }
    }

    /// Walk the forward DAG: advisory lock, ensure ledger tables, create
    /// genesis roots not yet on the frontier, then run every pending step
    /// (steps whose sources all sit on the current frontier) in derived
    /// order. Fresh DB = empty frontier = replay everything from the roots.
    /// Returns the number of steps applied.
    pub fn up(&mut self, graph: &MigrationGraph) -> Result<usize, MigrateError> {
        self.client.query("SELECT pg_advisory_lock($1)", &[&ADVISORY_LOCK_KEY])?;
        let result = self.up_locked(graph);
        self.client.query("SELECT pg_advisory_unlock($1)", &[&ADVISORY_LOCK_KEY])?;
        result
    }

    fn up_locked(&mut self, graph: &MigrationGraph) -> Result<usize, MigrateError> {
        self.ensure_ledger()?;
        let mut frontier = self.frontier()?;

        // Genesis: roots whose physical table has no frontier entry yet are
        // created empty, at the start of history. Root DDL comes from the
        // source side of an outgoing edge (roots are never edge targets).
        for root in graph.roots() {
            if frontier.contains_key(root.table) {
                continue;
            }
            let schema = graph
                .edges()
                .iter()
                .find_map(|e| {
                    e.from
                        .iter()
                        .position(|f| f.version == root.version)
                        .map(|i| (e.from_schemas[i])())
                })
                .expect("a root always has an outgoing edge");
            let mut txn = self.client.transaction()?;
            txn.execute(&schema.create_sql(None), &[])?;
            txn.execute(
                &format!(
                    "INSERT INTO {}_frontier (table_name, version) VALUES ($1, $2)",
                    self.ledger_prefix
                ),
                &[&root.table, &root.version],
            )?;
            txn.commit()?;
            frontier.insert(root.table.to_string(), root.version.to_string());
        }

        let mut applied = 0;
        for step in graph.steps() {
            let pending = step
                .sources
                .iter()
                .all(|s| frontier.get(s.table).map(String::as_str) == Some(s.version));
            if !pending {
                continue;
            }
            self.run_step(graph, step)?;
            for dropped in &step.drops {
                frontier.remove(*dropped);
            }
            for target in &step.targets {
                frontier.insert(target.table.to_string(), target.version.to_string());
            }
            applied += 1;
        }
        Ok(applied)
    }

    /// Walk down `steps` steps in reverse log order.
    pub fn down(&mut self, _graph: &MigrationGraph, _steps: usize) -> Result<usize, MigrateError> {
        // TODO(v1-runner): reverse walk — refuse past a step with
        // `reversible == false`; APPEND `down` rows to the log (history is
        // never deleted). Needs the Grouped merge-join for fan-out downs.
        todo!("runner: down")
    }

    pub fn ensure_ledger(&mut self) -> Result<(), MigrateError> {
        self.client.batch_execute(&log_ddl(&self.ledger_prefix))?;
        self.client.batch_execute(&frontier_ddl(&self.ledger_prefix))?;
        Ok(())
    }

    /// Current frontier vector: physical table -> version id.
    pub fn frontier(&mut self) -> Result<HashMap<String, String>, MigrateError> {
        let rows = self
            .client
            .query(&format!("SELECT table_name, version FROM {}_frontier", self.ledger_prefix), &[])?;
        Ok(rows.iter().map(|r| (r.get("table_name"), r.get("version"))).collect())
    }

    /// One atomic step, one transaction:
    /// 1. `CREATE TABLE <target>__next` per edge target
    /// 2. run every edge (cursor over sources, `migrate` per unit, insert
    ///    into shadows)
    /// 3. swap: drop replaced tables, rename shadows into place, apply
    ///    derived DROPs
    /// 4. ledger log + frontier update, commit
    ///
    /// Crash recovery is deliberately dumb in v1: an uncommitted transaction
    /// vanishes entirely (shadows included), canonical data untouched —
    /// restart the step.
    fn run_step(&mut self, graph: &MigrationGraph, step: &Step) -> Result<(), MigrateError> {
        let mut txn = self.client.transaction()?;

        for &ei in &step.edges {
            let schema = (graph.edges()[ei].schema)();
            txn.execute(&schema.create_sql(Some(&shadow_name(schema.table))), &[])?;
        }

        {
            let mut cx = StepContext { txn: &mut txn };
            for &ei in &step.edges {
                (graph.edges()[ei].run)(&mut cx)?;
            }
        }

        // Atomic swap (transactional DDL): reads are done, replace tables.
        for target in &step.targets {
            if !step.creates.contains(&target.table) {
                txn.execute(&format!("DROP TABLE \"{}\"", target.table), &[])?;
            }
            txn.execute(
                &format!(
                    "ALTER TABLE \"{}\" RENAME TO \"{}\"",
                    shadow_name(target.table),
                    target.table
                ),
                &[],
            )?;
        }
        for dropped in &step.drops {
            txn.execute(&format!("DROP TABLE \"{dropped}\""), &[])?;
        }

        // Ledger: append the log row and materialize the new frontier in the
        // same transaction, so neither can drift from the data.
        let edges_json = edges_json(graph, step);
        txn.execute(
            &format!(
                "INSERT INTO {}_log (step_id, direction, edges, code_hash, status, started_at, finished_at) \
                 VALUES ($1, 'up', $2::text::jsonb, '', 'applied', now(), now())",
                self.ledger_prefix
            ),
            // TODO(v1): code_hash is empty until body hashing lands.
            &[&step.id.0, &edges_json],
        )?;
        for dropped in &step.drops {
            txn.execute(
                &format!("DELETE FROM {}_frontier WHERE table_name = $1", self.ledger_prefix),
                &[dropped],
            )?;
        }
        for target in &step.targets {
            txn.execute(
                &format!(
                    "INSERT INTO {}_frontier (table_name, version) VALUES ($1, $2) \
                     ON CONFLICT (table_name) DO UPDATE SET version = EXCLUDED.version",
                    self.ledger_prefix
                ),
                &[&target.table, &target.version],
            )?;
        }

        txn.commit()?;
        Ok(())
    }
}

fn edges_json(graph: &MigrationGraph, step: &Step) -> String {
    let entries: Vec<String> = step
        .edges
        .iter()
        .map(|&ei| {
            let e = &graph.edges()[ei];
            let from: Vec<String> =
                e.from.iter().map(|f| format!("\"{}\"", f.version)).collect();
            format!("{{\"from\":[{}],\"to\":\"{}\"}}", from.join(","), e.to.version)
        })
        .collect();
    format!("[{}]", entries.join(","))
}
