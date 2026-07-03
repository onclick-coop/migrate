//! The 2-colored migration graph: nodes are version structs, edges are
//! `Migrate`/`MigrateDown` impls. Everything the runner does — step grouping,
//! ordering, table creates/drops, reversibility — is *derived* here, never
//! declared.
//!
//! There is no global DB version: DB state is the frontier *vector* (one
//! version per table). Topological order constrains only real edges; the
//! relative order of steps in disconnected components is intentionally
//! unspecified — any linearization reaches the same frontier. See PLAN.md.

use std::fmt;

use crate::edge::MigrationEdge;
use crate::source::TableRef;

/// Stable identity of an atomic step: hash of (from versions, sorted target
/// versions). Deliberately excludes the code hash — editing a migration body
/// after application is a drift *warning*, not a new step.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StepId(pub String);

/// One atomic step: all forward edges sharing the same source version
/// snapshot, plus the DDL derived for it. Executed as a single transaction
/// (shadow tables + atomic swap).
#[derive(Debug, Clone)]
pub struct Step {
    pub id: StepId,
    /// Indices into [`MigrationGraph::edges`].
    pub edges: Vec<usize>,
    /// Physical tables this step creates (target `NAME` no prior version
    /// claims).
    pub creates: Vec<&'static str>,
    /// Physical tables this step drops in the swap txn (source table with no
    /// successor edge targeting the same `NAME`).
    pub drops: Vec<&'static str>,
    /// Whether reverse edges fully reconstruct EVERY source table of this
    /// step (per-step, not per-edge). The runner refuses to walk down past a
    /// step where this is false.
    pub reversible: bool,
}

/// Graph validation failure — reported before the database is ever touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    /// Two edges in one step target the same physical table.
    DuplicateTargetInStep { step: String, table: &'static str },
    /// A physical `NAME` is claimed at ambiguous positions across the chain.
    AmbiguousNameClaim { table: &'static str },
    /// A cycle exists within a single color class.
    CycleInColor { color: &'static str, at: &'static str },
    /// A reverse edge has no forward edge to mirror.
    ReverseWithoutForward { from: &'static str, to: &'static str },
    /// Reverse edges cover only part of a forward step's source tables.
    PartialReverseCoverage { step: String, missing: &'static str },
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateTargetInStep { step, table } => {
                write!(f, "step {step}: two edges target table `{table}`")
            }
            Self::AmbiguousNameClaim { table } => {
                write!(f, "table `{table}` is claimed at ambiguous chain positions")
            }
            Self::CycleInColor { color, at } => {
                write!(f, "cycle in {color} edges at version `{at}`")
            }
            Self::ReverseWithoutForward { from, to } => {
                write!(f, "reverse edge `{from}` -> `{to}` mirrors no forward edge")
            }
            Self::PartialReverseCoverage { step, missing } => {
                write!(f, "step {step}: down impls do not reconstruct `{missing}`")
            }
        }
    }
}

impl std::error::Error for GraphError {}

/// The validated 2-colored graph.
pub struct MigrationGraph {
    edges: Vec<MigrationEdge>,
}

impl MigrationGraph {
    /// Build and validate the graph from flat edge registrations.
    pub fn new(edges: Vec<MigrationEdge>) -> Result<Self, GraphError> {
        let graph = Self { edges };
        graph.validate()?;
        Ok(graph)
    }

    pub fn edges(&self) -> &[MigrationEdge] {
        &self.edges
    }

    /// Conflict validation, per PLAN.md — fail before touching the DB.
    // TODO(v1): implement each rule (tracked by the ignored tests in
    // tests/graph_rules.rs):
    //   - duplicate NAME targets within a step
    //   - ambiguous NAME claims across chain positions
    //   - cycle within a color class
    //   - reverse edge with no forward mirror
    //   - partial reverse coverage of a step's source tables
    fn validate(&self) -> Result<(), GraphError> {
        Ok(())
    }

    /// Atomic steps in a valid execution order: group forward edges by shared
    /// source version snapshot, topologically sort the forward DAG, derive
    /// creates/drops and per-step reversibility.
    pub fn steps(&self) -> Vec<Step> {
        // TODO(v1): grouping + topo sort + DDL derivation + reversibility.
        todo!("derive atomic steps from the forward DAG")
    }

    /// Genesis roots: version structs that appear as a `From` but never as a
    /// target — created as empty tables at the start of history. The initial
    /// schema is just these roots; no special init migration exists.
    pub fn roots(&self) -> Vec<TableRef> {
        // TODO(v1)
        todo!("derive genesis roots")
    }
}
