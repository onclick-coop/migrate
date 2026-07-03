//! TDD scaffolding for the graph derivation and validation rules (PLAN.md).
//! Each ignored test names one rule; implementing `MigrationGraph::validate`
//! / `steps` / `roots` means turning these on one by one.

#[test]
#[ignore = "v1 TODO: step grouping"]
fn groups_forward_impls_sharing_a_from_version_into_one_step() {
    todo!("all forward edges with the same source version snapshot form one atomic step")
}

#[test]
#[ignore = "v1 TODO: ordering"]
fn orders_steps_by_topological_sort_of_the_forward_dag() {
    todo!("X->Y runs before Y->Z; only real edges constrain order")
}

#[test]
#[ignore = "v1 TODO: ordering"]
fn disconnected_components_are_mutually_unordered() {
    todo!("A->B vs X->Y: any linearization is valid; DB state is the frontier vector")
}

#[test]
#[ignore = "v1 TODO: DDL derivation"]
fn derives_create_for_a_target_name_no_prior_version_claims() {
    todo!("UserV2 -> Address: `addresses` is CREATEd by that step")
}

#[test]
#[ignore = "v1 TODO: DDL derivation"]
fn derives_drop_for_a_source_with_no_successor_claiming_its_name() {
    todo!("a table nothing migrates forward is DROPped in the same swap txn")
}

#[test]
#[ignore = "v1 TODO: genesis"]
fn derives_genesis_roots_as_from_but_never_target() {
    todo!("UserV1 is a root: created empty at the start of history; no init migration")
}

#[test]
#[ignore = "v1 TODO: reversibility"]
fn step_is_reversible_only_with_full_reverse_coverage_of_its_sources() {
    todo!("reverse edges must reconstruct EVERY source table of the forward step")
}

#[test]
#[ignore = "v1 TODO: validation"]
fn rejects_two_edges_in_one_step_targeting_the_same_table() {
    todo!("GraphError::DuplicateTargetInStep")
}

#[test]
#[ignore = "v1 TODO: validation"]
fn rejects_ambiguous_name_claims_across_chain_positions() {
    todo!("GraphError::AmbiguousNameClaim")
}

#[test]
#[ignore = "v1 TODO: validation"]
fn rejects_cycles_within_a_color_class() {
    todo!("GraphError::CycleInColor — each color class must be a DAG")
}

#[test]
#[ignore = "v1 TODO: validation"]
fn rejects_reverse_edges_with_no_forward_mirror() {
    todo!("GraphError::ReverseWithoutForward")
}

#[test]
#[ignore = "v1 TODO: validation"]
fn rejects_partial_reverse_coverage() {
    todo!("GraphError::PartialReverseCoverage")
}

#[test]
#[ignore = "v1 TODO: ledger"]
fn step_id_is_a_stable_hash_of_from_and_sorted_targets() {
    todo!("ledger::step_id — stable across processes; code hash deliberately excluded")
}
