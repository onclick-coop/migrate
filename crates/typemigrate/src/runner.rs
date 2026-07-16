//! The Postgres runner: executes what the graph derived, one atomic step per
//! transaction. Synchronous (`postgres`, the blocking wrapper over
//! tokio-postgres) — migrations are a batch job; async buys nothing and
//! would infect the type-erased `RunFn` signatures.
//!
//! Direction asymmetry (settled 2026-07-02): `up`'s target is implicit — the
//! graph is the source of truth for "desired", so pending = walk the whole
//! forward DAG. `down`'s target is a point in *history*, which lives in the
//! log, so downs are log-driven with graph assistance: a [`DownTo`] selector
//! resolves to a dependency-closed set of currently-applied steps, executed
//! in reverse log order. Plan ([`Runner::plan_down`]) and execution
//! ([`Runner::run_down`]) are split so dragged-along tables and blocking
//! irreversible steps are visible before anything runs.

use std::collections::{HashMap, HashSet};

use postgres::Client;

use crate::edge::{StepContext, shadow_name};
use crate::error::MigrateError;
use crate::graph::{MigrationGraph, Step, StepId};
use crate::ledger::{DEFAULT_PREFIX, frontier_ddl, log_ddl};
use crate::source::{TableRef, table_ref};
use crate::table::Table;

/// Fixed key for `pg_advisory_lock`, held for the whole run so concurrent
/// instances cannot race the swap.
pub const ADVISORY_LOCK_KEY: i64 = 0x7479_7065_6d69_6772; // "typemigr"

/// Selector for a *history-addressed* down walk ("undo that run").
/// State-addressed rollback ("take users back to `UserV2`") is
/// [`Runner::plan_sync`] with a pinned [`Target`] — pins superseded the old
/// count-based (`Steps(n)`) and per-table selectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownTo {
    /// Revert every step applied by the most recent run still in effect.
    LastRun,
}

/// One step of a down plan, in execution order (most recent first).
#[derive(Debug, Clone)]
pub struct PlannedDown {
    /// Index into [`MigrationGraph::steps`].
    pub step: usize,
    pub step_id: StepId,
    /// Log seq of the latest `up` row for this step.
    pub seq: i64,
    /// Current versions this down consumes (the forward step's targets).
    pub reverts: Vec<TableRef>,
    /// Versions this down reconstructs (the forward step's sources).
    pub restores: Vec<TableRef>,
}

/// An inspectable, validated down plan: every entry is reversible, and the
/// set is dependency-closed. Execute with [`Runner::run_down`].
#[derive(Debug, Clone, Default)]
pub struct DownPlan {
    pub entries: Vec<PlannedDown>,
}

/// Declarative target state: the DAG heads by default, with explicit *pins*
/// holding named tables at named versions. Absence means "head" — the
/// common path declares nothing (no list to forget to maintain); a pin is a
/// deliberate hold or rollback. Rollback-by-deploying-old-code falls out:
/// an old commit's pins describe its era's state.
#[derive(Debug, Clone, Default)]
pub struct Target {
    pins: Vec<TableRef>,
    complete: bool,
}

impl Target {
    /// Everything at its head — equivalent to `up()`.
    pub fn heads() -> Self {
        Self::default()
    }

    /// Exactly the declared state: every table in the [`Frontier`] tuple is
    /// pinned, and the plan must end with **no other tables live**
    /// (unreachable declarations error instead of silently leaving extras).
    /// This is the frontier config wearing its third hat: the same tuple
    /// that gates the app and feeds `check_frontier` drives sync — deploying
    /// an old commit and syncing to *its* declared state is rollback.
    ///
    /// [`Frontier`]: crate::frontier::Frontier
    pub fn exactly<F: crate::frontier::Frontier>() -> Self {
        Self {
            pins: F::tables(),
            complete: true,
        }
    }

    /// Hold `T`'s table at `T`'s version. Steps are atomic, so sibling
    /// tables produced by the same steps unwind too — the plan makes every
    /// consequence visible before execution.
    pub fn pin<T: Table>(mut self) -> Self {
        self.pins.push(table_ref::<T>());
        self
    }

    pub fn pins(&self) -> &[TableRef] {
        &self.pins
    }
}

/// One forward step of a sync plan.
#[derive(Debug, Clone)]
pub struct PlannedUp {
    /// Index into [`MigrationGraph::steps`].
    pub step: usize,
    pub step_id: StepId,
    pub sources: Vec<TableRef>,
    pub targets: Vec<TableRef>,
}

/// An inspectable, validated sync plan: downs (reverse log order, executed
/// first), then ups (topological order), and the frontier the database ends
/// at. Execute with [`Runner::run_sync`] — a plan containing downs is
/// consented to by inspecting and running it, same contract as `run_down`.
#[derive(Debug, Clone, Default)]
pub struct SyncPlan {
    pub downs: Vec<PlannedDown>,
    pub ups: Vec<PlannedUp>,
    /// Projected frontier after the plan runs (table -> version). Tables
    /// removed by unwinding (e.g. one created by a step a pin reverts) are
    /// simply absent — visible before anything executes.
    pub frontier: HashMap<String, String>,
}

impl SyncPlan {
    pub fn is_empty(&self) -> bool {
        self.downs.is_empty() && self.ups.is_empty()
    }
}

/// What [`Runner::run_sync`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyncReport {
    pub reverted: usize,
    pub applied: usize,
}

pub struct Runner<'a> {
    client: &'a mut Client,
    ledger_prefix: String,
}

impl<'a> Runner<'a> {
    pub fn new(client: &'a mut Client) -> Self {
        Self {
            client,
            ledger_prefix: DEFAULT_PREFIX.to_string(),
        }
    }

    pub fn with_ledger_prefix(client: &'a mut Client, prefix: impl Into<String>) -> Self {
        Self {
            client,
            ledger_prefix: prefix.into(),
        }
    }

    /// Walk the forward DAG: advisory lock, ensure ledger tables, create
    /// genesis roots not yet on the frontier, then run every pending step
    /// (steps whose sources all sit on the current frontier) in derived
    /// order. Fresh DB = empty frontier = replay everything from the roots.
    /// Returns the number of steps applied.
    ///
    /// Code drift ([`Runner::check_drift`]) is reported to stderr before
    /// anything runs — edited history is warned about, never re-run.
    pub fn up(&mut self, graph: &MigrationGraph) -> Result<usize, MigrateError> {
        self.locked(|runner| {
            for warning in runner.check_drift(graph)? {
                eprintln!("typemigrate warning: {warning}");
            }
            runner.up_locked(graph)
        })
    }

    /// Compare each currently-applied step's logged code hash against this
    /// graph's. A mismatch means a migration body was edited *after* it ran
    /// — surfaced as a warning, never a re-run (the hash is deliberately not
    /// part of step identity). Steps without hashes (manifest or hand-built
    /// edges, or pre-hash history) are exempt.
    pub fn check_drift(&mut self, graph: &MigrationGraph) -> Result<Vec<String>, MigrateError> {
        self.ensure_ledger()?;
        let rows = self.client.query(
            &format!(
                "SELECT DISTINCT ON (step_id) step_id, direction, code_hash \
                 FROM {}_log ORDER BY step_id, seq DESC",
                self.ledger_prefix
            ),
            &[],
        )?;
        let applied: HashMap<String, String> = rows
            .iter()
            .filter(|r| r.get::<_, String>("direction") == "up")
            .map(|r| (r.get("step_id"), r.get("code_hash")))
            .collect();
        let mut warnings = Vec::new();
        for step in graph.steps() {
            let Some(logged) = applied.get(&step.id.0) else {
                continue;
            };
            let current = combined_code_hash(graph, &step.edges);
            if !logged.is_empty() && !current.is_empty() && *logged != current {
                warnings.push(format!(
                    "step [{}] was edited after it was applied (code hash changed); history \
                     will NOT be re-run — write a new migration instead",
                    step_label(&step.sources)
                ));
            }
        }
        Ok(warnings)
    }

    fn locked<T>(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<T, MigrateError>,
    ) -> Result<T, MigrateError> {
        self.client
            .query("SELECT pg_advisory_lock($1)", &[&ADVISORY_LOCK_KEY])?;
        let result = body(self);
        self.client
            .query("SELECT pg_advisory_unlock($1)", &[&ADVISORY_LOCK_KEY])?;
        result
    }

    fn up_locked(&mut self, graph: &MigrationGraph) -> Result<usize, MigrateError> {
        self.ensure_ledger()?;
        let run_id = self.next_run_id()?;
        let mut frontier = self.frontier()?;
        self.ensure_roots(graph, &mut frontier)?;

        let mut applied = 0;
        for step in graph.steps() {
            let pending = step
                .sources
                .iter()
                .all(|s| frontier.get(s.table).map(String::as_str) == Some(s.version));
            if !pending {
                continue;
            }
            self.run_step_up(graph, step, run_id)?;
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

    /// Resolve a [`DownTo`] selector against the log and the graph into a
    /// validated plan. Read-only; fails (rather than returning a partial
    /// plan) if any required step is irreversible, missing from the current
    /// graph, or the selection cannot be dependency-closed.
    pub fn plan_down(
        &mut self,
        graph: &MigrationGraph,
        to: DownTo,
    ) -> Result<DownPlan, MigrateError> {
        self.ensure_ledger()?;
        let steps = graph.steps();
        let applied = self.applied_up_rows()?;
        let applied_seq: HashMap<&str, i64> = applied
            .iter()
            .map(|(id, seq, _)| (id.as_str(), *seq))
            .collect();
        let step_of_id: HashMap<&str, usize> = steps
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id.0.as_str(), i))
            .collect();

        let mut selected: Vec<usize> = Vec::new();
        match to {
            DownTo::LastRun => {
                let Some(last_run) = applied.iter().map(|(_, _, run)| *run).max() else {
                    return Err(MigrateError::new("no applied steps to revert"));
                };
                for (id, _, run) in &applied {
                    if *run == last_run {
                        let si = step_of_id.get(id.as_str()).copied().ok_or_else(|| {
                            MigrateError::new(format!(
                                "step `{id}` is applied in the log but does not exist in the \
                                 current graph"
                            ))
                        })?;
                        selected.push(si);
                    }
                }
            }
        }

        let entries = assemble_down_entries(steps, &applied_seq, selected)?;
        simulate_downs(self.frontier()?, steps, &entries)?;
        Ok(DownPlan { entries })
    }

    /// Resolve a declared [`Target`] against the database into a mixed plan:
    /// downs for tables past their pins (with dependency closure — coupled
    /// tables unwind too, visibly), ups for everything behind its reachable
    /// head, and the projected end frontier. Read-only; fails if a pinned
    /// state is unreachable (no down coverage, unknown table/version).
    pub fn plan_sync(
        &mut self,
        graph: &MigrationGraph,
        target: &Target,
    ) -> Result<SyncPlan, MigrateError> {
        self.ensure_ledger()?;
        let steps = graph.steps();
        for (i, pin) in target.pins().iter().enumerate() {
            if target.pins()[..i].iter().any(|p| p.table == pin.table) {
                return Err(MigrateError::new(format!(
                    "table `{}` is pinned more than once",
                    pin.table
                )));
            }
        }
        let applied = self.applied_up_rows()?;
        let applied_seq: HashMap<&str, i64> = applied
            .iter()
            .map(|(id, seq, _)| (id.as_str(), *seq))
            .collect();
        let frontier = self.frontier()?;

        // --- Downs: for each pin sitting below the current frontier, walk
        // the chain back, pulling in the dependency closure. Dead ends
        // (unapplied history, table created here, pin ahead of frontier)
        // just stop the walk — the final projection check reports anything
        // unreachable.
        let mut selected: Vec<usize> = Vec::new();
        let mut selected_set: HashSet<usize> = HashSet::new();
        for pin in target.pins() {
            let Some(mut current) = frontier.get(pin.table).cloned() else {
                continue;
            };
            while current != pin.version {
                let Some(producer) = steps.iter().position(|s| {
                    s.targets
                        .iter()
                        .any(|t| t.table == pin.table && t.version == current)
                }) else {
                    break;
                };
                if !applied_seq.contains_key(steps[producer].id.0.as_str()) {
                    break;
                }
                extend_down_closure(
                    steps,
                    &applied_seq,
                    &mut selected,
                    &mut selected_set,
                    producer,
                );
                current = match steps[producer]
                    .sources
                    .iter()
                    .find(|s| s.table == pin.table)
                {
                    Some(source) => source.version.to_string(),
                    None => break, // the pin's table is created by this step
                };
            }
        }
        let downs = assemble_down_entries(steps, &applied_seq, selected)?;
        let mut sim = simulate_downs(frontier, steps, &downs)?;

        // --- Ups: the pending walk over the post-down state, with pins as
        // ceilings — a step consuming a pinned version would move past the
        // pin, so it (and transitively its dependents, via the pending
        // mechanics) is skipped. Genesis roots are projected in first.
        for root in graph.roots() {
            sim.entry(root.table.to_string())
                .or_insert_with(|| root.version.to_string());
        }
        let mut ups = Vec::new();
        for (si, step) in steps.iter().enumerate() {
            if selected_set.contains(&si) || step.sources.iter().any(|s| target.pins().contains(s))
            {
                continue;
            }
            let pending = step
                .sources
                .iter()
                .all(|s| sim.get(s.table).map(String::as_str) == Some(s.version));
            if !pending {
                continue;
            }
            ups.push(PlannedUp {
                step: si,
                step_id: step.id.clone(),
                sources: step.sources.clone(),
                targets: step.targets.clone(),
            });
            for dropped in &step.drops {
                sim.remove(*dropped);
            }
            for t in &step.targets {
                sim.insert(t.table.to_string(), t.version.to_string());
            }
        }

        // --- Every pin must be exactly reached.
        for pin in target.pins() {
            if sim.get(pin.table).map(String::as_str) != Some(pin.version) {
                let actual = sim
                    .get(pin.table)
                    .map(|v| format!("`{v}`"))
                    .unwrap_or_else(|| "absent".to_string());
                return Err(MigrateError::new(format!(
                    "cannot reach pinned `{}` at `{}`: the plan would end with the table {actual}",
                    pin.table, pin.version
                )));
            }
        }

        // --- A complete declaration (`Target::exactly`) is exhaustive: the
        // plan must not leave undeclared tables live. (Coupled tables a pin
        // unwinds are naturally absent; this catches the rest.)
        if target.complete {
            let mut extras: Vec<(&String, &String)> = sim
                .iter()
                .filter(|(table, _)| !target.pins().iter().any(|p| p.table == table.as_str()))
                .collect();
            extras.sort();
            if let Some((table, version)) = extras.first() {
                return Err(MigrateError::new(format!(
                    "declared state is incomplete: the plan would leave `{table}` live at \
                     `{version}`, which the declaration does not include — declare it, or use \
                     Target::heads() with pins for a partial hold"
                )));
            }
        }

        Ok(SyncPlan {
            downs,
            ups,
            frontier: sim,
        })
    }

    /// Execute a plan from [`Runner::plan_sync`]: advisory lock, downs in
    /// reverse log order, then ups in derived order — each step one
    /// transaction, all re-validated against the live frontier (a stale plan
    /// fails, never corrupts).
    pub fn run_sync(
        &mut self,
        graph: &MigrationGraph,
        plan: &SyncPlan,
    ) -> Result<SyncReport, MigrateError> {
        self.locked(|runner| {
            for warning in runner.check_drift(graph)? {
                eprintln!("typemigrate warning: {warning}");
            }
            runner.ensure_ledger()?;
            let run_id = runner.next_run_id()?;
            let mut frontier = runner.frontier()?;
            let mut report = SyncReport::default();

            for entry in &plan.downs {
                let step = &graph.steps()[entry.step];
                for t in &step.targets {
                    if frontier.get(t.table).map(String::as_str) != Some(t.version) {
                        return Err(MigrateError::new(format!(
                            "database state changed since the plan was made: expected `{}` at \
                             version `{}`",
                            t.table, t.version
                        )));
                    }
                }
                runner.run_step_down(graph, step, run_id)?;
                for created in &step.creates {
                    frontier.remove(*created);
                }
                for source in &step.sources {
                    frontier.insert(source.table.to_string(), source.version.to_string());
                }
                report.reverted += 1;
            }

            runner.ensure_roots(graph, &mut frontier)?;
            for planned in &plan.ups {
                let step = &graph.steps()[planned.step];
                let pending = step
                    .sources
                    .iter()
                    .all(|s| frontier.get(s.table).map(String::as_str) == Some(s.version));
                if !pending {
                    return Err(MigrateError::new(format!(
                        "database state changed since the plan was made: step [{}] is no longer \
                         pending",
                        step_label(&step.sources)
                    )));
                }
                runner.run_step_up(graph, step, run_id)?;
                for dropped in &step.drops {
                    frontier.remove(*dropped);
                }
                for target in &step.targets {
                    frontier.insert(target.table.to_string(), target.version.to_string());
                }
                report.applied += 1;
            }
            Ok(report)
        })
    }

    /// Latest-`up` log rows (step id, seq, run id), most recent first.
    fn applied_up_rows(&mut self) -> Result<Vec<(String, i64, i64)>, MigrateError> {
        let rows = self.client.query(
            &format!(
                "SELECT DISTINCT ON (step_id) step_id, seq, direction, run_id \
                 FROM {}_log ORDER BY step_id, seq DESC",
                self.ledger_prefix
            ),
            &[],
        )?;
        let mut applied: Vec<(String, i64, i64)> = rows
            .iter()
            .filter(|r| r.get::<_, String>("direction") == "up")
            .map(|r| (r.get("step_id"), r.get("seq"), r.get("run_id")))
            .collect();
        applied.sort_by_key(|(_, seq, _)| std::cmp::Reverse(*seq));
        Ok(applied)
    }

    /// Execute a plan from [`Runner::plan_down`]: advisory lock, then each
    /// planned step in reverse log order (one transaction each), appending
    /// `down` rows to the log — history is never deleted. Re-validates
    /// against the live frontier, so a stale plan fails instead of
    /// corrupting.
    pub fn run_down(
        &mut self,
        graph: &MigrationGraph,
        plan: &DownPlan,
    ) -> Result<usize, MigrateError> {
        self.locked(|runner| runner.run_down_locked(graph, plan))
    }

    fn run_down_locked(
        &mut self,
        graph: &MigrationGraph,
        plan: &DownPlan,
    ) -> Result<usize, MigrateError> {
        self.ensure_ledger()?;
        let run_id = self.next_run_id()?;
        let mut frontier = self.frontier()?;
        let mut reverted = 0;
        for entry in &plan.entries {
            let step = &graph.steps()[entry.step];
            for t in &step.targets {
                if frontier.get(t.table).map(String::as_str) != Some(t.version) {
                    return Err(MigrateError::new(format!(
                        "database state changed since the plan was made: expected `{}` at \
                         version `{}`",
                        t.table, t.version
                    )));
                }
            }
            self.run_step_down(graph, step, run_id)?;
            for created in &step.creates {
                frontier.remove(*created);
            }
            for source in &step.sources {
                frontier.insert(source.table.to_string(), source.version.to_string());
            }
            reverted += 1;
        }
        Ok(reverted)
    }

    /// Genesis: roots whose physical table has no frontier entry yet are
    /// created empty, at the start of history. Root DDL comes from the
    /// source side of an outgoing edge (roots are never edge targets).
    /// Idempotent.
    fn ensure_roots(
        &mut self,
        graph: &MigrationGraph,
        frontier: &mut HashMap<String, String>,
    ) -> Result<(), MigrateError> {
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
        Ok(())
    }

    pub fn ensure_ledger(&mut self) -> Result<(), MigrateError> {
        self.client.batch_execute(&log_ddl(&self.ledger_prefix))?;
        self.client
            .batch_execute(&frontier_ddl(&self.ledger_prefix))?;
        Ok(())
    }

    /// The runtime leg of the frontier-config tie: the declared frontier
    /// (the app's gateway aliases) must match the database's live frontier.
    /// Run it at application startup — it catches deploy skew (e.g. an old
    /// binary, compiled against an older declaration, pointed at a newer
    /// database) before any query decodes against the wrong shape.
    pub fn check_frontier<F: crate::frontier::Frontier>(&mut self) -> Result<(), MigrateError> {
        let db = self.frontier()?;
        match crate::frontier::diff_frontier(&F::tables(), &db, "the database frontier") {
            None => Ok(()),
            Some(detail) => Err(MigrateError::new(format!(
                "declared frontier does not match the database: {detail}"
            ))),
        }
    }

    /// Current frontier vector: physical table -> version id.
    pub fn frontier(&mut self) -> Result<HashMap<String, String>, MigrateError> {
        let rows = self.client.query(
            &format!(
                "SELECT table_name, version FROM {}_frontier",
                self.ledger_prefix
            ),
            &[],
        )?;
        Ok(rows
            .iter()
            .map(|r| (r.get("table_name"), r.get("version")))
            .collect())
    }

    fn next_run_id(&mut self) -> Result<i64, MigrateError> {
        let row = self.client.query_one(
            &format!(
                "SELECT COALESCE(MAX(run_id), 0) + 1 FROM {}_log",
                self.ledger_prefix
            ),
            &[],
        )?;
        Ok(row.get(0))
    }

    /// One atomic forward step, one transaction:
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
    fn run_step_up(
        &mut self,
        graph: &MigrationGraph,
        step: &Step,
        run_id: i64,
    ) -> Result<(), MigrateError> {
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

        // FKs pin the tables being replaced or dropped: detach first.
        let mut detached = Vec::new();
        for target in &step.targets {
            if !step.creates.contains(&target.table) {
                detached.extend(detach_incoming_fks(&mut txn, target.table)?);
            }
        }
        for dropped in &step.drops {
            detached.extend(detach_incoming_fks(&mut txn, dropped)?);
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
        let renamed: Vec<&str> = step.targets.iter().map(|t| t.table).collect();
        reattach_fks(&mut txn, detached, &renamed, &step.drops)?;

        // Ledger: append the log row and materialize the new frontier in the
        // same transaction, so neither can drift from the data.
        let edges_json = edges_json(graph, &step.edges);
        let code_hash = combined_code_hash(graph, &step.edges);
        txn.execute(
            &format!(
                "INSERT INTO {}_log (step_id, run_id, direction, edges, code_hash, status, \
                 started_at, finished_at) \
                 VALUES ($1, $2, 'up', $3::text::jsonb, $4, 'applied', now(), now())",
                self.ledger_prefix
            ),
            &[&step.id.0, &run_id, &edges_json, &code_hash],
        )?;
        for dropped in &step.drops {
            txn.execute(
                &format!(
                    "DELETE FROM {}_frontier WHERE table_name = $1",
                    self.ledger_prefix
                ),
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

    /// One atomic down step: the mirror of [`Runner::run_step_up`]. Reverse
    /// edges rebuild the forward step's sources in shadows; the swap
    /// restores them; the forward step's `creates` are dropped (they cease
    /// to exist below this step) and its `drops` come back via the reverse
    /// coverage rule. A `down` row is APPENDED to the log.
    fn run_step_down(
        &mut self,
        graph: &MigrationGraph,
        step: &Step,
        run_id: i64,
    ) -> Result<(), MigrateError> {
        let mut txn = self.client.transaction()?;

        for &ri in &step.reverse_edges {
            let schema = (graph.edges()[ri].schema)();
            txn.execute(&schema.create_sql(Some(&shadow_name(schema.table))), &[])?;
        }

        {
            let mut cx = StepContext { txn: &mut txn };
            for &ri in &step.reverse_edges {
                (graph.edges()[ri].run)(&mut cx)?;
            }
        }

        // FKs pin the tables being replaced or dropped: detach first.
        let target_tables: HashSet<&str> = step.targets.iter().map(|t| t.table).collect();
        let mut detached = Vec::new();
        for source in &step.sources {
            if target_tables.contains(source.table) {
                detached.extend(detach_incoming_fks(&mut txn, source.table)?);
            }
        }
        for created in &step.creates {
            detached.extend(detach_incoming_fks(&mut txn, created)?);
        }

        // Swap back: restore every source table. A source that the forward
        // step rewrote (same NAME among targets) currently exists and is
        // dropped first; a source the forward step dropped does not, so the
        // shadow renames straight into place.
        for source in &step.sources {
            if target_tables.contains(source.table) {
                txn.execute(&format!("DROP TABLE \"{}\"", source.table), &[])?;
            }
            txn.execute(
                &format!(
                    "ALTER TABLE \"{}\" RENAME TO \"{}\"",
                    shadow_name(source.table),
                    source.table
                ),
                &[],
            )?;
        }
        for created in &step.creates {
            txn.execute(&format!("DROP TABLE \"{created}\""), &[])?;
        }
        let renamed: Vec<&str> = step.sources.iter().map(|s| s.table).collect();
        reattach_fks(&mut txn, detached, &renamed, &step.creates)?;

        let edges_json = edges_json(graph, &step.reverse_edges);
        let code_hash = combined_code_hash(graph, &step.reverse_edges);
        txn.execute(
            &format!(
                "INSERT INTO {}_log (step_id, run_id, direction, edges, code_hash, status, \
                 started_at, finished_at) \
                 VALUES ($1, $2, 'down', $3::text::jsonb, $4, 'applied', now(), now())",
                self.ledger_prefix
            ),
            &[&step.id.0, &run_id, &edges_json, &code_hash],
        )?;
        for created in &step.creates {
            txn.execute(
                &format!(
                    "DELETE FROM {}_frontier WHERE table_name = $1",
                    self.ledger_prefix
                ),
                &[created],
            )?;
        }
        for source in &step.sources {
            txn.execute(
                &format!(
                    "INSERT INTO {}_frontier (table_name, version) VALUES ($1, $2) \
                     ON CONFLICT (table_name) DO UPDATE SET version = EXCLUDED.version",
                    self.ledger_prefix
                ),
                &[&source.table, &source.version],
            )?;
        }

        txn.commit()?;
        Ok(())
    }
}

/// One code hash per step: the sorted, joined hashes of its edges (empty
/// entries — manifest/hand-built edges — are skipped; all-empty steps yield
/// "" and are exempt from drift detection).
fn combined_code_hash(graph: &MigrationGraph, edge_indices: &[usize]) -> String {
    let mut hashes: Vec<&str> = edge_indices
        .iter()
        .map(|&ei| graph.edges()[ei].code_hash)
        .filter(|h| !h.is_empty())
        .collect();
    hashes.sort_unstable();
    hashes.join("+")
}

/// FOREIGN KEY constraints pin the tables they reference: DROP/RENAME in
/// the swap would fail (or silently cascade). Before the swap, capture and
/// drop every FK pointing AT `table` (from live tables and this step's
/// shadows alike — pg_catalog sees both); after the swap, re-add them by
/// their saved definition, which re-resolves table names to the swapped-in
/// replacements. Returns (referrer, constraint name, definition).
fn detach_incoming_fks(
    txn: &mut postgres::Transaction<'_>,
    table: &str,
) -> Result<Vec<(String, String, String)>, MigrateError> {
    let rows = txn.query(
        "SELECT conrelid::regclass::text AS referrer, conname::text AS name, \
                pg_get_constraintdef(oid) AS def \
         FROM pg_constraint WHERE contype = 'f' AND confrelid = $1::text::regclass",
        &[&table],
    )?;
    let mut detached = Vec::with_capacity(rows.len());
    for row in &rows {
        let (referrer, name, def): (String, String, String) =
            (row.get("referrer"), row.get("name"), row.get("def"));
        txn.execute(
            &format!("ALTER TABLE {referrer} DROP CONSTRAINT \"{name}\""),
            &[],
        )?;
        detached.push((referrer, name, def));
    }
    Ok(detached)
}

/// Re-add detached FKs after the swap. Referrers that were shadows get
/// mapped to their post-rename names; referrers dropped by the step are
/// skipped (their constraints died with them). A re-add whose referenced
/// table no longer exists fails loudly — an FK pointing at a dropped table
/// is a conflict the developer must resolve, not silently discard.
fn reattach_fks(
    txn: &mut postgres::Transaction<'_>,
    detached: Vec<(String, String, String)>,
    renamed_shadows: &[&str],
    dropped: &[&str],
) -> Result<(), MigrateError> {
    for (referrer, name, def) in detached {
        let bare = referrer.rsplit('.').next().unwrap_or(&referrer);
        if dropped.contains(&bare) {
            continue;
        }
        let target = renamed_shadows
            .iter()
            .find(|t| shadow_name(t) == bare)
            .map(|t| format!("\"{t}\""))
            .unwrap_or_else(|| referrer.clone());
        txn.execute(
            &format!("ALTER TABLE {target} ADD CONSTRAINT \"{name}\" {def}"),
            &[],
        )?;
    }
    Ok(())
}

fn step_label(sources: &[TableRef]) -> String {
    sources
        .iter()
        .map(|s| s.version)
        .collect::<Vec<_>>()
        .join("+")
}

/// Add `producer` and everything that consumed its outputs (transitively,
/// over currently-applied steps) to the selection — dependents first.
fn extend_down_closure(
    steps: &[Step],
    applied_seq: &HashMap<&str, i64>,
    selected: &mut Vec<usize>,
    selected_set: &mut HashSet<usize>,
    producer: usize,
) {
    let mut stack = vec![producer];
    while let Some(si) = stack.pop() {
        if selected_set.contains(&si) {
            continue;
        }
        let deps: Vec<usize> = steps[si]
            .targets
            .iter()
            .filter_map(|t| {
                steps.iter().position(|s2| {
                    s2.sources.iter().any(|src| src.version == t.version)
                        && applied_seq.contains_key(s2.id.0.as_str())
                })
            })
            .filter(|sj| !selected_set.contains(sj))
            .collect();
        if deps.is_empty() {
            selected_set.insert(si);
            selected.push(si);
        } else {
            stack.push(si);
            stack.extend(deps);
        }
    }
}

/// Turn selected step indices into validated down entries: each must be
/// currently applied and reversible. Sorted into reverse log order.
fn assemble_down_entries(
    steps: &[Step],
    applied_seq: &HashMap<&str, i64>,
    selected: Vec<usize>,
) -> Result<Vec<PlannedDown>, MigrateError> {
    let mut entries: Vec<PlannedDown> = selected
        .into_iter()
        .map(|si| {
            let step = &steps[si];
            let seq = *applied_seq.get(step.id.0.as_str()).ok_or_else(|| {
                MigrateError::new(format!(
                    "step [{}] is not currently applied",
                    step_label(&step.sources)
                ))
            })?;
            if !step.reversible {
                return Err(MigrateError::new(format!(
                    "step [{}] cannot be walked down: it has no (full) reverse coverage",
                    step_label(&step.sources)
                )));
            }
            Ok(PlannedDown {
                step: si,
                step_id: step.id.clone(),
                seq,
                reverts: step.targets.clone(),
                restores: step.sources.clone(),
            })
        })
        .collect::<Result<_, MigrateError>>()?;
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.seq));
    Ok(entries)
}

/// Simulate the unwind against the live frontier — catches selections that
/// aren't dependency-closed, whatever produced them — and return the
/// post-down state.
fn simulate_downs(
    mut sim: HashMap<String, String>,
    steps: &[Step],
    entries: &[PlannedDown],
) -> Result<HashMap<String, String>, MigrateError> {
    for entry in entries {
        let step = &steps[entry.step];
        for t in &step.targets {
            if sim.get(t.table).map(String::as_str) != Some(t.version) {
                return Err(MigrateError::new(format!(
                    "plan is not dependency-closed (or state changed): expected `{}` at \
                     version `{}` when unwinding step [{}]",
                    t.table,
                    t.version,
                    step_label(&step.sources)
                )));
            }
        }
        for created in &step.creates {
            sim.remove(*created);
        }
        for source in &step.sources {
            sim.insert(source.table.to_string(), source.version.to_string());
        }
    }
    Ok(sim)
}

fn edges_json(graph: &MigrationGraph, edge_indices: &[usize]) -> String {
    let entries: Vec<String> = edge_indices
        .iter()
        .map(|&ei| {
            let e = &graph.edges()[ei];
            let from: Vec<String> = e
                .from
                .iter()
                .map(|f| format!("\"{}\"", f.version))
                .collect();
            format!(
                "{{\"from\":[{}],\"to\":\"{}\"}}",
                from.join(","),
                e.to.version
            )
        })
        .collect();
    format!("[{}]", entries.join(","))
}
