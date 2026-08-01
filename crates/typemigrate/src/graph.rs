//! The 2-colored migration graph: nodes are version structs, edges are
//! `Migrate`/`MigrateDown` impls. Everything the runner does — step grouping,
//! ordering, table creates/drops, reversibility — is *derived* here, never
//! declared.
//!
//! There is no global DB version: DB state is the frontier *vector* (one
//! version per table). Topological order constrains only real edges; the
//! relative order of steps in disconnected components is intentionally
//! unspecified — any linearization reaches the same frontier. See PLAN.md.

use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::edge::{EdgeColor, MigrationEdge};
use crate::ledger;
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
    /// Forward edges of this step: indices into [`MigrationGraph::edges`].
    pub edges: Vec<usize>,
    /// Reverse edges that walk this step down: indices into
    /// [`MigrationGraph::edges`].
    pub reverse_edges: Vec<usize>,
    /// Source versions consumed by this step (deduplicated; a `Grouped` edge
    /// contributes all its sources).
    pub sources: Vec<TableRef>,
    /// Target versions produced by this step (one per forward edge).
    pub targets: Vec<TableRef>,
    /// Physical tables this step creates (target `NAME` not claimed by any of
    /// the step's sources).
    pub creates: Vec<&'static str>,
    /// Physical tables this step drops in the swap txn (source table with no
    /// edge of this step targeting the same `NAME`).
    pub drops: Vec<&'static str>,
    /// Whether reverse edges fully reconstruct EVERY source table of this
    /// step (per-step, not per-edge; partial coverage is a validation error,
    /// so this is simply "has reverse edges"). The runner refuses to walk
    /// down past a step where this is false.
    pub reversible: bool,
}

/// Graph validation failure — reported before the database is ever touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    /// Two edges in one step target the same physical table.
    DuplicateTargetInStep { step: String, table: &'static str },
    /// Two edges (in any steps) produce the same version. A version has
    /// exactly one birth — a second producer would silently rewrite the
    /// first's output. Trait coherence prevents one *type* having two
    /// producers, but the graph's identity is the VERSION_ID *string*: two
    /// same-named structs in different modules are two types with one
    /// identity (fix with `#[version(id = "...")]`), and hand-built edge
    /// lists bypass coherence entirely. (Identical re-registrations of the
    /// SAME type are deduplicated before this check.)
    DuplicateProducer {
        version: &'static str,
        first: &'static str,
        second: &'static str,
    },
    /// A declared frontier table at generation 1 (a root) is also a forward
    /// edge's target — contradictory: roots are never produced.
    DeclaredRootIsTarget { version: &'static str },
    /// A physical `NAME` is claimed at ambiguous chain positions: more than
    /// one version claiming `NAME` is a "chain head" (not produced by a step
    /// that consumes another claimant of `NAME`), so their relative order —
    /// and thus which is live when — is undefined.
    AmbiguousNameClaim { table: &'static str },
    /// A cycle exists within a single color class (or among the atomic steps
    /// after grouping, which contracts versions consumed together).
    CycleInColor {
        color: &'static str,
        at: &'static str,
    },
    /// A reverse edge has no forward step to mirror: its target must be a
    /// source of some forward step, and all its sources must be targets of
    /// that same step.
    ReverseWithoutForward {
        from: &'static str,
        to: &'static str,
    },
    /// Reverse edges cover only part of a forward step's source tables.
    PartialReverseCoverage { step: String, missing: &'static str },
    /// The declared frontier does not match the graph's derived heads.
    FrontierMismatch { detail: String },
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateTargetInStep { step, table } => {
                write!(f, "step [{step}]: two edges target table `{table}`")
            }
            Self::DuplicateProducer {
                version,
                first,
                second,
            } => {
                if first == second {
                    write!(
                        f,
                        "version `{version}` (type `{first}`) is registered more than once"
                    )
                } else {
                    write!(
                        f,
                        "version id `{version}` is claimed by two distinct types: `{first}` and \
                         `{second}` — disambiguate one with #[version(id = \"...\")]"
                    )
                }
            }
            Self::DeclaredRootIsTarget { version } => {
                write!(
                    f,
                    "declared frontier claims `{version}` is a root (generation 1), but a \
                     forward migration produces it"
                )
            }
            Self::AmbiguousNameClaim { table } => {
                write!(f, "table `{table}` is claimed at ambiguous chain positions")
            }
            Self::CycleInColor { color, at } => {
                write!(f, "cycle in {color} edges at version `{at}`")
            }
            Self::ReverseWithoutForward { from, to } => {
                write!(f, "reverse edge `{from}` -> `{to}` mirrors no forward step")
            }
            Self::PartialReverseCoverage { step, missing } => {
                write!(
                    f,
                    "step [{step}]: down impls do not reconstruct `{missing}`"
                )
            }
            Self::FrontierMismatch { detail } => {
                write!(
                    f,
                    "declared frontier does not match the graph's heads: {detail}"
                )
            }
        }
    }
}

impl std::error::Error for GraphError {}

/// The validated 2-colored graph, with its derived atomic steps.
#[derive(Debug)]
pub struct MigrationGraph {
    edges: Vec<MigrationEdge>,
    steps: Vec<Step>,
    roots: Vec<TableRef>,
    /// Schemas for roots seeded from a declared frontier (zero-migration
    /// roots have no edge to carry their shape).
    seeded_root_schemas: Vec<(TableRef, fn() -> crate::table::Schema)>,
}

impl MigrationGraph {
    /// Build the graph from flat edge registrations: validates every rule and
    /// derives steps, ordering, DDL, and reversibility. Fails before the
    /// database is ever touched.
    ///
    /// Identical re-registrations of one impl (e.g. a doubled `#[migration]`
    /// attribute, or the same type listed twice in a `MigrationList`) are the
    /// same edge and dedup silently; only genuinely *distinct* producers of
    /// one version are an error.
    pub fn new(mut edges: Vec<MigrationEdge>) -> Result<Self, GraphError> {
        let mut seen: HashSet<(&'static str, EdgeColor, Vec<&'static str>, &'static str)> =
            HashSet::new();
        edges.retain(|e| {
            seen.insert((
                e.type_name,
                e.color,
                e.from.iter().map(|f| f.version).collect(),
                e.to.version,
            ))
        });
        let (steps, roots) = derive(&edges)?;
        Ok(Self {
            edges,
            steps,
            roots,
            seeded_root_schemas: Vec::new(),
        })
    }

    /// [`MigrationGraph::new`], plus roots seeded from a declared frontier:
    /// a declared table at generation 1 that no edge knows about is an
    /// UN-MIGRATED root — live and creatable at genesis purely by
    /// declaration (the zero-migration schema case). Used by
    /// `Migrator::new` with `Database::Tables`.
    pub fn with_frontier<F: crate::frontier::Frontier>(
        edges: Vec<MigrationEdge>,
    ) -> Result<Self, GraphError> {
        let mut graph = Self::new(edges)?;
        let schemas = F::schemas();
        for (i, table_ref) in F::TABLES.iter().enumerate() {
            if F::GENERATIONS[i] != 1 {
                continue;
            }
            // Runtime mirror of the const rule (VALID's messages are
            // literal-only): a declared root cannot also be produced.
            if graph
                .edges
                .iter()
                .any(|e| e.color == EdgeColor::Forward && e.to.version == table_ref.version)
            {
                return Err(GraphError::DeclaredRootIsTarget {
                    version: table_ref.version,
                });
            }
            if !graph.roots.contains(table_ref) {
                graph.roots.push(*table_ref);
                graph.seeded_root_schemas.push((*table_ref, schemas[i]));
            }
        }
        Ok(graph)
    }

    /// The schema of a frontier-seeded root (edge-derived roots carry
    /// theirs on their outgoing edges instead).
    pub fn seeded_root_schema(&self, root: &TableRef) -> Option<fn() -> crate::table::Schema> {
        self.seeded_root_schemas
            .iter()
            .find(|(r, _)| r == root)
            .map(|(_, schema)| *schema)
    }

    /// Build the graph from every `#[migration]`-annotated impl linked into
    /// the program (collected via `inventory`): writing the impl IS the
    /// registration. Edges are sorted for a link-order-independent result
    /// (execution order among disconnected components carries no semantic
    /// meaning either way).
    pub fn from_registry() -> Result<Self, GraphError> {
        let mut edges: Vec<MigrationEdge> = inventory::iter::<crate::edge::RegisteredEdge>()
            .map(|registered| (registered.0)())
            .collect();
        edges.sort_by_key(|e| {
            (
                e.to.version,
                e.from.first().map(|f| f.version),
                e.color == EdgeColor::Reverse,
            )
        });
        Self::new(edges)
    }

    pub fn edges(&self) -> &[MigrationEdge] {
        &self.edges
    }

    /// Atomic steps in a valid execution order (topological over the forward
    /// DAG; disconnected components fall back to registration order, which is
    /// NOT a semantic promise — any linearization is equally valid).
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// Genesis roots: versions that appear as a forward `From` but are never
    /// a forward target — created as empty tables at the start of history.
    /// The initial schema is just these roots; no special init migration
    /// exists.
    pub fn roots(&self) -> &[TableRef] {
        &self.roots
    }

    /// The graph's derived heads: the frontier vector a full `up` walk ends
    /// at (replay the steps' frontier effects from the roots). Sorted by
    /// table name.
    pub fn heads(&self) -> Vec<TableRef> {
        let mut frontier: HashMap<&'static str, TableRef> =
            self.roots.iter().map(|r| (r.table, *r)).collect();
        for step in &self.steps {
            for dropped in &step.drops {
                frontier.remove(dropped);
            }
            for target in &step.targets {
                frontier.insert(target.table, *target);
            }
        }
        let mut heads: Vec<TableRef> = frontier.into_values().collect();
        heads.sort_by_key(|r| r.table);
        heads
    }

    /// The CI leg of the frontier-config tie: the declared frontier (the
    /// same version structs the app's gateway aliases name) must be exactly
    /// this graph's derived heads. Catches "migrated but not yet declared" —
    /// the staleness the gateway alone can't see. Run it in a unit test.
    pub fn check_frontier<F: crate::frontier::Frontier>(&self) -> Result<(), GraphError> {
        let heads: HashMap<String, String> = self
            .heads()
            .into_iter()
            .map(|r| (r.table.to_string(), r.version.to_string()))
            .collect();
        match crate::frontier::diff_frontier(&F::tables(), &heads, "the graph's heads") {
            None => Ok(()),
            Some(detail) => Err(GraphError::FrontierMismatch { detail }),
        }
    }
}

/// Skeleton of a step before ordering/DDL derivation.
struct Skeleton {
    edges: Vec<usize>,
    sources: Vec<TableRef>,
    targets: Vec<TableRef>,
}

fn step_label(sources: &[TableRef]) -> String {
    sources
        .iter()
        .map(|s| s.version)
        .collect::<Vec<_>>()
        .join("+")
}

fn derive(edges: &[MigrationEdge]) -> Result<(Vec<Step>, Vec<TableRef>), GraphError> {
    let forward: Vec<usize> = (0..edges.len())
        .filter(|&i| edges[i].color == EdgeColor::Forward)
        .collect();
    let reverse: Vec<usize> = (0..edges.len())
        .filter(|&i| edges[i].color == EdgeColor::Reverse)
        .collect();

    // Each color class must be a DAG over versions.
    check_color_dag(edges, &forward, "forward")?;
    check_color_dag(edges, &reverse, "reverse")?;

    // --- Validation: every version has at most one producing edge, across
    // ALL steps (the per-step duplicate-target rule can't see two producers
    // living in different steps, and the ambiguity rule counts claimants,
    // not producers). Reverse edges are covered separately by the per-step
    // coverage bookkeeping, since a version is consumed by exactly one step.
    let mut produced: HashMap<&'static str, &'static str> = HashMap::new();
    for &i in &forward {
        let version = edges[i].to.version;
        if let Some(first) = produced.insert(version, edges[i].type_name) {
            return Err(GraphError::DuplicateProducer {
                version,
                first,
                second: edges[i].type_name,
            });
        }
    }

    // --- Step grouping: union-find over shared source versions. Edges
    // consuming the same version consume the same snapshot (after the swap
    // that version no longer physically exists), so they are one atomic step;
    // a Grouped edge welds the groups of all its sources together.
    let mut version_ix: HashMap<&'static str, usize> = HashMap::new();
    let mut parent: Vec<usize> = Vec::new();
    for &i in &forward {
        for f in &edges[i].from {
            if !version_ix.contains_key(f.version) {
                version_ix.insert(f.version, parent.len());
                parent.push(parent.len());
            }
        }
    }
    for &i in &forward {
        let first = version_ix[edges[i].from[0].version];
        for f in &edges[i].from[1..] {
            union(&mut parent, first, version_ix[f.version]);
        }
    }

    // Collect edges per group, in registration order of their first edge.
    let mut group_of_root: HashMap<usize, usize> = HashMap::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for &i in &forward {
        let root = find(&mut parent, version_ix[edges[i].from[0].version]);
        let g = *group_of_root.entry(root).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[g].push(i);
    }

    let skeletons: Vec<Skeleton> = groups
        .into_iter()
        .map(|edge_ixs| {
            let mut sources: Vec<TableRef> = Vec::new();
            let mut targets: Vec<TableRef> = Vec::new();
            for &i in &edge_ixs {
                for f in &edges[i].from {
                    if !sources.iter().any(|s| s.version == f.version) {
                        sources.push(*f);
                    }
                }
                targets.push(edges[i].to);
            }
            Skeleton {
                edges: edge_ixs,
                sources,
                targets,
            }
        })
        .collect();

    // --- Validation: two edges in one step targeting the same table.
    for s in &skeletons {
        for (i, target) in s.targets.iter().enumerate() {
            if s.targets[..i].iter().any(|t| t.table == target.table) {
                return Err(GraphError::DuplicateTargetInStep {
                    step: step_label(&s.sources),
                    table: target.table,
                });
            }
        }
    }

    // Which step consumes each version.
    let mut consumed_by: HashMap<&'static str, usize> = HashMap::new();
    for (si, s) in skeletons.iter().enumerate() {
        for src in &s.sources {
            consumed_by.insert(src.version, si);
        }
    }

    // --- Ordering: topological sort at step level (grouping contracts
    // versions consumed together, which can introduce cycles the version-
    // level check can't see). Lowest registration index first, so the order
    // is deterministic; cross-component order carries no meaning.
    let n = skeletons.len();
    let mut successors: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut indegree = vec![0usize; n];
    for (si, s) in skeletons.iter().enumerate() {
        for t in &s.targets {
            if let Some(&sj) = consumed_by.get(t.version) {
                successors[si].push(sj);
                indegree[sj] += 1;
            }
        }
    }
    let mut order: Vec<usize> = Vec::with_capacity(n);
    let mut done = vec![false; n];
    while order.len() < n {
        let Some(next) = (0..n).find(|&i| !done[i] && indegree[i] == 0) else {
            let stuck = (0..n).find(|&i| !done[i]).expect("some step must be stuck");
            return Err(GraphError::CycleInColor {
                color: "forward (steps)",
                at: skeletons[stuck].sources[0].version,
            });
        };
        done[next] = true;
        order.push(next);
        for &sj in &successors[next] {
            indegree[sj] -= 1;
        }
    }

    // --- Validation: ambiguous NAME claims. For each physical table, the
    // versions claiming it must form one chain: every claimant except the
    // head must be produced by the step consuming the previous claimant. Two
    // heads means two unordered lives of the same physical table.
    let mut nodes: Vec<TableRef> = Vec::new();
    for &i in &forward {
        for r in edges[i].from.iter().chain(std::iter::once(&edges[i].to)) {
            if !nodes.iter().any(|nd| nd.version == r.version) {
                nodes.push(*r);
            }
        }
    }
    let mut names: Vec<&'static str> = Vec::new();
    for node in &nodes {
        if !names.contains(&node.table) {
            names.push(node.table);
        }
    }
    for name in names {
        let heads = nodes
            .iter()
            .filter(|v| v.table == name)
            .filter(|v| {
                // chained = produced by a step that consumes a claimant of `name`
                !skeletons.iter().any(|s| {
                    s.targets.iter().any(|t| t.version == v.version)
                        && s.sources.iter().any(|u| u.table == name)
                })
            })
            .count();
        if heads > 1 {
            return Err(GraphError::AmbiguousNameClaim { table: name });
        }
    }

    // --- Reverse edges: each must mirror a forward step (its target is a
    // source of that step, all its sources are targets of that step), and
    // per step the mirrors must reconstruct EVERY source or none.
    let mut coverage: Vec<Vec<&'static str>> = vec![Vec::new(); n];
    let mut reverse_of: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &ri in &reverse {
        let r = &edges[ri];
        let Some(&si) = consumed_by.get(r.to.version) else {
            return Err(GraphError::ReverseWithoutForward {
                from: r.from[0].version,
                to: r.to.version,
            });
        };
        for f in &r.from {
            if !skeletons[si].targets.iter().any(|t| t.version == f.version) {
                return Err(GraphError::ReverseWithoutForward {
                    from: f.version,
                    to: r.to.version,
                });
            }
        }
        if coverage[si].contains(&r.to.version) {
            return Err(GraphError::DuplicateTargetInStep {
                step: step_label(&skeletons[si].sources),
                table: r.to.table,
            });
        }
        coverage[si].push(r.to.version);
        reverse_of[si].push(ri);
    }
    for (si, s) in skeletons.iter().enumerate() {
        if coverage[si].is_empty() {
            continue; // no downs at all: irreversible, not an error
        }
        if let Some(missing) = s
            .sources
            .iter()
            .find(|src| !coverage[si].contains(&src.version))
        {
            return Err(GraphError::PartialReverseCoverage {
                step: step_label(&s.sources),
                missing: missing.version,
            });
        }
    }

    // --- Genesis roots: forward sources that are never forward targets.
    let mut roots: Vec<TableRef> = Vec::new();
    for &i in &forward {
        for f in &edges[i].from {
            let is_target = forward.iter().any(|&j| edges[j].to.version == f.version);
            if !is_target && !roots.iter().any(|r| r.version == f.version) {
                roots.push(*f);
            }
        }
    }

    // --- Assemble steps in execution order, with derived DDL.
    let steps = order
        .into_iter()
        .map(|si| {
            let s = &skeletons[si];
            let from_versions: Vec<&str> = s.sources.iter().map(|r| r.version).collect();
            let target_versions: Vec<&str> = s.targets.iter().map(|r| r.version).collect();
            Step {
                id: ledger::step_id(&from_versions, &target_versions),
                edges: s.edges.clone(),
                reverse_edges: reverse_of[si].clone(),
                creates: s
                    .targets
                    .iter()
                    .filter(|t| !s.sources.iter().any(|src| src.table == t.table))
                    .map(|t| t.table)
                    .collect(),
                drops: s
                    .sources
                    .iter()
                    .filter(|src| !s.targets.iter().any(|t| t.table == src.table))
                    .map(|src| src.table)
                    .collect(),
                reversible: !coverage[si].is_empty(),
                sources: s.sources.clone(),
                targets: s.targets.clone(),
            }
        })
        .collect();

    Ok((steps, roots))
}

/// Kahn's algorithm over one color class of edges, at version granularity.
fn check_color_dag(
    edges: &[MigrationEdge],
    class: &[usize],
    color: &'static str,
) -> Result<(), GraphError> {
    let mut ix: HashMap<&'static str, usize> = HashMap::new();
    let mut versions: Vec<&'static str> = Vec::new();
    for &i in class {
        for r in edges[i].from.iter().chain(std::iter::once(&edges[i].to)) {
            if !ix.contains_key(r.version) {
                ix.insert(r.version, versions.len());
                versions.push(r.version);
            }
        }
    }
    let mut arcs: Vec<(usize, usize)> = Vec::new();
    for &i in class {
        let to = ix[edges[i].to.version];
        for f in &edges[i].from {
            arcs.push((ix[f.version], to));
        }
    }
    let n = versions.len();
    let mut successors: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut indegree = vec![0usize; n];
    for (from, to) in arcs {
        successors[from].push(to);
        indegree[to] += 1;
    }
    let mut done = vec![false; n];
    let mut processed = 0;
    while let Some(next) = (0..n).find(|&i| !done[i] && indegree[i] == 0) {
        done[next] = true;
        processed += 1;
        for &t in &successors[next] {
            indegree[t] -= 1;
        }
    }
    if processed < n {
        let at = (0..n)
            .find(|&i| !done[i])
            .map(|i| versions[i])
            .expect("cycle member");
        return Err(GraphError::CycleInColor { color, at });
    }
    Ok(())
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

fn union(parent: &mut [usize], a: usize, b: usize) {
    let (ra, rb) = (find(parent, a), find(parent, b));
    if ra != rb {
        parent[ra] = rb;
    }
}
