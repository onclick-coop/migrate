//! The graph derivation and validation rules from PLAN.md, one test per
//! rule, against hand-built edge fixtures (no trait impls needed —
//! `MigrationEdge` fields are public precisely so the graph engine is
//! testable as plain data).

use typemigrate::{
    D1, EdgeColor, GraphError, MigrateError, MigrationEdge, MigrationGraph, Postgres, Schema,
    Sqlite, TableRef,
};

fn t(table: &'static str, version: &'static str, generation: u32) -> TableRef {
    TableRef {
        table,
        version,
        generation,
    }
}

fn schema_stub() -> Schema {
    Schema {
        table: "stub",
        columns: vec![],
        indexes: &[],
    }
}

fn run_stub_pg(_: &mut <Postgres as typemigrate::Backend>::Cx<'_>) -> Result<(), MigrateError> {
    Ok(())
}

fn run_stub_sqlite(_: &mut <Sqlite as typemigrate::Backend>::Cx<'_>) -> Result<(), MigrateError> {
    Ok(())
}

fn run_stub_d1(_: &mut <D1 as typemigrate::Backend>::Cx<'_>) -> Result<(), MigrateError> {
    Ok(())
}

fn edge(from: &[TableRef], to: TableRef) -> MigrationEdge {
    MigrationEdge {
        from: from.to_vec(),
        from_schemas: vec![schema_stub as fn() -> Schema; from.len()],
        to,
        schema: schema_stub,
        run_pg: run_stub_pg,
        run_sqlite: run_stub_sqlite,
        run_d1: run_stub_d1,
        // Distinct per (from, to) fixture edge, so the identical-edge dedup
        // in MigrationGraph::new never collapses deliberate duplicates.
        type_name: to.version,
        code_hash: "",
    }
}

/// A fixture edge whose generations grade it forward (asserted, so a
/// mis-generationed fixture fails loudly rather than testing the wrong rule).
fn fwd(from: &[TableRef], to: TableRef) -> MigrationEdge {
    let e = edge(from, to);
    assert_eq!(e.color(), Some(EdgeColor::Forward), "fixture must be forward");
    e
}

/// A fixture edge whose generations grade it reverse (asserted).
fn rev(from: &[TableRef], to: TableRef) -> MigrationEdge {
    let e = edge(from, to);
    assert_eq!(e.color(), Some(EdgeColor::Reverse), "fixture must be reverse");
    e
}

// ---------------------------------------------------------------------------
// Derivation

#[test]
fn groups_forward_impls_sharing_a_from_version_into_one_step() {
    let graph = MigrationGraph::new(vec![
        fwd(&[t("users", "UserV1", 1)], t("users", "UserV2", 2)),
        fwd(&[t("users", "UserV2", 2)], t("users", "UserV3", 3)),
        fwd(&[t("users", "UserV2", 2)], t("addresses", "Address", 3)),
    ])
    .unwrap();
    assert_eq!(graph.steps().len(), 2);
    // Both consumers of the UserV2 snapshot form one atomic step.
    assert_eq!(graph.steps()[1].edges.len(), 2);
    assert_eq!(graph.steps()[1].sources, vec![t("users", "UserV2", 2)]);
}

#[test]
fn a_grouped_edge_welds_its_sources_into_one_step() {
    let graph = MigrationGraph::new(vec![
        // fan-in consumes both snapshots...
        fwd(
            &[t("users", "UserV3", 3), t("addresses", "Address", 3)],
            t("users", "UserV4", 4),
        ),
        // ...so an independent consumer of one of them joins the same step
        fwd(&[t("addresses", "Address", 3)], t("audit", "Audit", 4)),
    ])
    .unwrap();
    assert_eq!(graph.steps().len(), 1);
    assert_eq!(graph.steps()[0].edges.len(), 2);
}

#[test]
fn orders_steps_by_topological_sort_of_the_forward_dag() {
    // Registered deliberately out of order: Y->Z before X->Y.
    let graph = MigrationGraph::new(vec![
        fwd(&[t("things", "Y", 2)], t("things", "Z", 3)),
        fwd(&[t("things", "X", 1)], t("things", "Y", 2)),
    ])
    .unwrap();
    let order: Vec<&str> = graph.steps().iter().map(|s| s.sources[0].version).collect();
    assert_eq!(order, vec!["X", "Y"]);
}

#[test]
fn disconnected_components_are_mutually_unordered() {
    // No edge relates the two chains: any linearization reaches the same
    // frontier vector, so the graph promises only each component's internal
    // order (the deterministic result is registration order, which carries
    // no semantic meaning).
    let graph = MigrationGraph::new(vec![
        fwd(&[t("a", "A1", 1)], t("a", "A2", 2)),
        fwd(&[t("x", "X1", 1)], t("x", "X2", 2)),
    ])
    .unwrap();
    let sources: Vec<&str> = graph.steps().iter().map(|s| s.sources[0].version).collect();
    assert_eq!(sources.len(), 2);
    assert!(sources.contains(&"A1"));
    assert!(sources.contains(&"X1"));
}

#[test]
fn derives_create_for_a_target_name_no_prior_version_claims() {
    let graph = MigrationGraph::new(vec![
        fwd(&[t("users", "UserV2", 2)], t("users", "UserV3", 3)),
        fwd(&[t("users", "UserV2", 2)], t("addresses", "Address", 3)),
    ])
    .unwrap();
    // "addresses" is new; "users" is a rewrite of an existing table.
    assert_eq!(graph.steps()[0].creates, vec!["addresses"]);
}

#[test]
fn derives_drop_for_a_source_with_no_successor_claiming_its_name() {
    let graph = MigrationGraph::new(vec![fwd(
        &[t("users", "UserV3", 3), t("addresses", "Address", 3)],
        t("users", "UserV4", 4),
    )])
    .unwrap();
    // The fan-in folds addresses into users: nothing targets "addresses".
    assert_eq!(graph.steps()[0].drops, vec!["addresses"]);
    assert!(graph.steps()[0].creates.is_empty());
}

#[test]
fn derives_genesis_roots_as_from_but_never_target() {
    let graph = MigrationGraph::new(vec![
        fwd(&[t("users", "UserV1", 1)], t("users", "UserV2", 2)),
        fwd(&[t("users", "UserV2", 2)], t("users", "UserV3", 3)),
        fwd(&[t("users", "UserV2", 2)], t("addresses", "Address", 3)),
        // UserV2 is a reverse target; roots must consider forward edges only.
        rev(
            &[t("users", "UserV3", 3), t("addresses", "Address", 3)],
            t("users", "UserV2", 2),
        ),
    ])
    .unwrap();
    assert_eq!(graph.roots().to_vec(), vec![t("users", "UserV1", 1)]);
}

#[test]
fn step_is_reversible_only_with_full_reverse_coverage_of_its_sources() {
    let graph = MigrationGraph::new(vec![
        fwd(&[t("users", "UserV1", 1)], t("users", "UserV2", 2)),
        fwd(&[t("users", "UserV2", 2)], t("users", "UserV3", 3)),
        fwd(&[t("users", "UserV2", 2)], t("addresses", "Address", 3)),
        rev(
            &[t("users", "UserV3", 3), t("addresses", "Address", 3)],
            t("users", "UserV2", 2),
        ),
    ])
    .unwrap();
    let steps = graph.steps();
    assert!(!steps[0].reversible(), "UserV1 step has no down");
    assert!(steps[1].reversible(), "split step is fully covered");
    assert_eq!(steps[1].reverse_edges.len(), 1);
}

// ---------------------------------------------------------------------------
// Validation

#[test]
fn rejects_two_edges_in_one_step_targeting_the_same_table() {
    let err = MigrationGraph::new(vec![
        fwd(&[t("users", "UserV2", 2)], t("users", "UserV3a", 3)),
        fwd(&[t("users", "UserV2", 2)], t("users", "UserV3b", 3)),
    ])
    .unwrap_err();
    assert!(
        matches!(
            err,
            GraphError::DuplicateTargetInStep { table: "users", .. }
        ),
        "{err}"
    );
}

#[test]
fn rejects_multiple_producers_of_one_version() {
    // Two steps (different sources) both producing users@UserX: each passes
    // the per-step duplicate-target rule, and the ambiguity rule counts
    // UserX once — but whichever step ran second would silently rewrite the
    // first's output. A version has exactly one birth.
    let err = MigrationGraph::new(vec![
        fwd(&[t("users", "UserA", 1)], t("users", "UserX", 2)),
        fwd(&[t("legacy", "LegacyB", 1)], t("users", "UserX", 2)),
    ])
    .unwrap_err();
    assert!(
        matches!(
            err,
            GraphError::DuplicateProducer {
                version: "UserX",
                ..
            }
        ),
        "{err}"
    );
}

#[test]
fn identical_edges_dedup_instead_of_erroring() {
    // The same impl registered twice (doubled attribute, repeated manifest
    // entry) is one edge, not a duplicate-producer error.
    let graph = MigrationGraph::new(vec![
        fwd(&[t("users", "UserV1", 1)], t("users", "UserV2", 2)),
        fwd(&[t("users", "UserV1", 1)], t("users", "UserV2", 2)),
    ])
    .unwrap();
    assert_eq!(graph.edges().len(), 1);
}

#[test]
fn rejects_one_version_id_used_with_two_identities() {
    // Two types in different modules can share a VERSION_ID string, and the
    // graph's identity IS that string. Accepting this would conflate the
    // two `UserV2`s into one node: orders/UserV2 is a genuine genesis root,
    // but the users/UserV2 producer would strip its root-ness, its table
    // would never be created, and the second step would run against a
    // table that doesn't exist.
    let err = MigrationGraph::new(vec![
        fwd(&[t("users", "UserV1", 1)], t("users", "UserV2", 2)),
        fwd(&[t("orders", "UserV2", 5)], t("orders", "OrderV2", 6)),
    ])
    .unwrap_err();
    assert!(
        matches!(
            err,
            GraphError::VersionIdConflict {
                version: "UserV2",
                ..
            }
        ),
        "{err}"
    );
}

#[test]
fn rejects_ambiguous_name_claims_across_chain_positions() {
    // Two unordered "lives" of the physical table "users": the V1->V2 chain,
    // and an unrelated chain that also claims "users" as a fresh target.
    let err = MigrationGraph::new(vec![
        fwd(&[t("users", "UserV1", 1)], t("users", "UserV2", 2)),
        fwd(&[t("legacy", "Legacy", 1)], t("users", "UsersRebuilt", 2)),
    ])
    .unwrap_err();
    assert!(
        matches!(err, GraphError::AmbiguousNameClaim { table: "users" }),
        "{err}"
    );
}

#[test]
fn rejects_edges_whose_endpoints_are_not_strictly_graded() {
    // Direction is derived from the generation grading, so an edge that is
    // neither strictly above nor strictly below its sources has no color.
    // (This also makes a version-level cycle unrepresentable: a cycle would
    // need a strictly monotone label to increase around a loop.)
    let err = MigrationGraph::new(vec![edge(
        &[t("users", "UserV1", 2)],
        t("users", "UserV1b", 2),
    )])
    .unwrap_err();
    assert!(
        matches!(
            err,
            GraphError::UngradedEdge {
                from: "UserV1",
                to: "UserV1b"
            }
        ),
        "{err}"
    );

    // Straddling a Grouped source's generations is equally directionless.
    let err = MigrationGraph::new(vec![edge(
        &[t("a", "A", 1), t("b", "B", 3)],
        t("c", "C", 2),
    )])
    .unwrap_err();
    assert!(
        matches!(err, GraphError::UngradedEdge { to: "C", .. }),
        "{err}"
    );
}

#[test]
fn rejects_step_level_cycles_introduced_by_grouping() {
    // Version-level acyclic, but grouping contracts {A, C} into one step:
    // that step produces B, B's step produces C, which the first step
    // consumes. Rejected in v1: executing it would require either holding
    // A's snapshot across transactions (unsound — the app writes between
    // steps) or a merged multi-generation transaction (future work). The
    // supported spelling is an explicit pass-through version — see
    // snapshot_passthrough_expresses_deferred_consumption below.
    let err = MigrationGraph::new(vec![
        fwd(&[t("a", "A", 1)], t("b", "B", 2)),
        fwd(&[t("b", "B", 2)], t("c", "C", 3)),
        fwd(&[t("a", "A", 1), t("c", "C", 3)], t("d", "D", 4)),
    ])
    .unwrap_err();
    assert!(matches!(err, GraphError::StepCycle { .. }), "{err}");
}

#[test]
fn rejects_step_cycles_even_when_every_source_set_is_an_antichain() {
    // Regression pin for a recorded negative result (GRAPH-MODEL.md): step
    // cycles do NOT reduce to "some step's source set is not an antichain",
    // so the step-level check cannot be replaced by any version-level
    // reachability test. Here the version graph is acyclic and both steps'
    // source sets ({A,B} and {C,D}) are antichains, yet the steps cycle:
    // S1 produces C which S2 consumes, S2 produces B which S1 consumes.
    let err = MigrationGraph::new(vec![
        fwd(&[t("a", "A", 1), t("b", "B", 2)], t("x", "X", 3)),
        fwd(&[t("a", "A", 1)], t("c", "C", 2)),
        fwd(&[t("c", "C", 2), t("d", "D", 1)], t("y", "Y", 3)),
        fwd(&[t("d", "D", 1)], t("b", "B", 2)),
    ])
    .unwrap_err();
    assert!(matches!(err, GraphError::StepCycle { .. }), "{err}");
}

#[test]
fn snapshot_passthrough_expresses_deferred_consumption() {
    // The legal spelling of "hold onto A until its dependents have run": an
    // identity migration A -> A2 (same NAME) reifies the held snapshot as a
    // version. A2 is captured in the same step/transaction that derives B
    // from A (same snapshot), and table "a" is auto-dropped when the fan-in
    // finally consumes A2.
    let graph = MigrationGraph::new(vec![
        fwd(&[t("a", "A", 1)], t("b", "B", 2)),
        fwd(&[t("a", "A", 1)], t("a", "A2", 2)), // pass-through
        fwd(&[t("b", "B", 2)], t("c", "C", 3)),
        fwd(&[t("a", "A2", 2), t("c", "C", 3)], t("d", "D", 4)),
    ])
    .unwrap();

    let order: Vec<&str> = graph.steps().iter().map(|s| s.sources[0].version).collect();
    assert_eq!(order, vec!["A", "B", "A2"]);
    let fan_in = &graph.steps()[2];
    assert_eq!(fan_in.sources, vec![t("a", "A2", 2), t("c", "C", 3)]);
    assert_eq!(fan_in.creates, vec!["d"]);
    // the held snapshot's table is released exactly when it's consumed
    assert_eq!(fan_in.drops, vec!["a", "c"]);
}

#[test]
fn rejects_reverse_edges_with_no_forward_mirror() {
    // No forward step consumes UserV2 at all.
    let err = MigrationGraph::new(vec![
        fwd(&[t("users", "UserV1", 1)], t("users", "UserV2", 2)),
        rev(&[t("users", "UserV3", 3)], t("users", "UserV2", 2)),
    ])
    .unwrap_err();
    assert!(
        matches!(err, GraphError::ReverseWithoutForward { to: "UserV2", .. }),
        "{err}"
    );

    // UserV1's step exists, but the reverse source isn't among its targets.
    let err = MigrationGraph::new(vec![
        fwd(&[t("users", "UserV1", 1)], t("users", "UserV2", 2)),
        rev(&[t("other", "Other", 2)], t("users", "UserV1", 1)),
    ])
    .unwrap_err();
    assert!(
        matches!(err, GraphError::ReverseWithoutForward { from: "Other", .. }),
        "{err}"
    );
}

#[test]
fn rejects_partial_reverse_coverage() {
    // The fan-in consumed two tables; the down only rebuilds one of them.
    let err = MigrationGraph::new(vec![
        fwd(
            &[t("users", "UserV3", 3), t("addresses", "Address", 3)],
            t("users", "UserV4", 4),
        ),
        rev(&[t("users", "UserV4", 4)], t("users", "UserV3", 3)),
    ])
    .unwrap_err();
    assert!(
        matches!(
            err,
            GraphError::PartialReverseCoverage {
                missing: "Address",
                ..
            }
        ),
        "{err}"
    );
}

#[test]
fn rejects_downs_that_do_not_read_every_step_target() {
    // The consumption face of the negation identity: the split produced
    // both users@U2 and addresses@A1, but the down rebuilds U1 from U2
    // alone — addresses would be dropped in the down swap without any body
    // seeing its rows. Structural loss is never silent: the down must READ
    // A1 (and may then discard it, explicitly, in its body).
    let err = MigrationGraph::new(vec![
        fwd(&[t("users", "U1", 1)], t("users", "U2", 2)),
        fwd(&[t("users", "U1", 1)], t("addresses", "A1", 2)),
        rev(&[t("users", "U2", 2)], t("users", "U1", 1)),
    ])
    .unwrap_err();
    assert!(
        matches!(
            err,
            GraphError::PartialReverseConsumption { missing: "A1", .. }
        ),
        "{err}"
    );
}

#[test]
fn grouping_is_transitive_across_grouped_edges() {
    // No edge shares a source with both others directly; the two Grouped
    // edges chain A~B and B~C, so all three snapshots are one step.
    let graph = MigrationGraph::new(vec![
        fwd(&[t("a", "A", 1), t("b", "B", 1)], t("ab", "Ab", 2)),
        fwd(&[t("b", "B", 1), t("c", "C", 1)], t("bc", "Bc", 2)),
        fwd(&[t("c", "C", 1)], t("c2", "C2", 2)),
    ])
    .unwrap();
    assert_eq!(graph.steps().len(), 1);
    assert_eq!(graph.steps()[0].edges.len(), 3);
    assert_eq!(graph.steps()[0].sources.len(), 3);
}

#[test]
fn full_table_lifecycle_split_then_fold_back() {
    // "addresses" is created by the split and dropped again by the fan-in;
    // the fan-in is reversible via two independent (non-Grouped) downs, one
    // per source table it must reconstruct.
    let graph = MigrationGraph::new(vec![
        fwd(&[t("users", "U1", 1)], t("users", "U2", 2)),
        fwd(&[t("users", "U1", 1)], t("addresses", "A1", 2)),
        fwd(
            &[t("users", "U2", 2), t("addresses", "A1", 2)],
            t("users", "U3", 3),
        ),
        rev(&[t("users", "U3", 3)], t("users", "U2", 2)),
        rev(&[t("users", "U3", 3)], t("addresses", "A1", 2)),
    ])
    .unwrap();

    let steps = graph.steps();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0].creates, vec!["addresses"]);
    assert!(steps[0].drops.is_empty());
    assert!(!steps[0].reversible());
    assert!(steps[1].creates.is_empty());
    assert_eq!(steps[1].drops, vec!["addresses"]);
    assert!(
        steps[1].reversible(),
        "both sources rebuilt by separate downs"
    );
    assert_eq!(steps[1].reverse_edges.len(), 2);
    assert_eq!(graph.roots().to_vec(), vec![t("users", "U1", 1)]);
}

#[test]
fn an_unmirrored_step_stays_irreversible_inside_a_mirrored_diamond() {
    // Negative-result pin (GRAPH-MODEL.md): step reversibility is NOT
    // "sources and targets share an SCC of the combined version digraph".
    // P (p1 -> {A, X}) and T ({B, X} -> TT) are both mirrored, so the arc
    // digraph connects A and B through X in both directions — yet S: A -> B
    // has no down and cannot be walked back (firing P's down needs BOTH A
    // and X live, and A is gone). Arc reachability loses conjunctive
    // enablement; the flag derives from the step's own validated downs.
    let graph = MigrationGraph::new(vec![
        fwd(&[t("p", "p1", 1)], t("a", "A", 2)),
        fwd(&[t("p", "p1", 1)], t("x", "X", 2)),
        rev(&[t("a", "A", 2), t("x", "X", 2)], t("p", "p1", 1)),
        fwd(&[t("a", "A", 2)], t("b", "B", 3)),
        fwd(&[t("b", "B", 3), t("x", "X", 2)], t("tt", "TT", 4)),
        rev(&[t("tt", "TT", 4)], t("b", "B", 3)),
        rev(&[t("tt", "TT", 4)], t("x", "X", 2)),
    ])
    .unwrap();
    let steps = graph.steps();
    assert_eq!(steps.len(), 3);
    assert!(steps[0].reversible(), "P is mirrored");
    assert!(!steps[1].reversible(), "S has no down — a one-way door");
    assert!(steps[2].reversible(), "T is mirrored");
}

// ---------------------------------------------------------------------------
// Ledger identity

#[test]
fn step_id_is_a_stable_hash_of_from_and_sorted_targets() {
    use typemigrate::ledger::step_id;
    let id = step_id(&["UserV2"], &["UserV3", "Address"]);
    // Target order must not matter (a step's edges have no inherent order).
    assert_eq!(id, step_id(&["UserV2"], &["Address", "UserV3"]));
    // Deterministic across calls (and processes: FNV-1a, no random state).
    assert_eq!(id, step_id(&["UserV2"], &["UserV3", "Address"]));
    // Sensitive to both sides.
    assert_ne!(id, step_id(&["UserV1"], &["UserV3", "Address"]));
    assert_ne!(id, step_id(&["UserV2"], &["UserV3"]));
    // Concatenation across the element boundary must not collide.
    assert_ne!(step_id(&["ab"], &["c"]), step_id(&["a"], &["bc"]));
}
