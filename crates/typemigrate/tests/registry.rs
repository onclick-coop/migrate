//! `#[migration]` self-registration: writing the impl IS the registration.
//! Lives in its own test binary so `MigrationGraph::from_registry()` sees
//! exactly the impls defined here.

use typemigrate::{
    EdgeColor, Entity, Id, IntoRows, Migrate, MigrateDown, MigrationGraph, Table, migration,
};

struct Widgets;
impl Entity for Widgets {
    type Raw = i64;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "widgets"]
struct WidgetV1 {
    #[key]
    id: Id<Widgets>,
    name: String,
}
impl typemigrate::Generation for WidgetV1 {
    type After = typemigrate::Root;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "widgets"]
struct WidgetV2 {
    #[key]
    id: Id<Widgets>,
    name: String,
    shiny: bool,
}

#[migration]
impl Migrate for WidgetV2 {
    type From = WidgetV1;
    type On = ();
    fn migrate(row: WidgetV1) -> impl IntoRows<Self> {
        WidgetV2 {
            id: row.id,
            name: row.name,
            shiny: false,
        }
    }
}

// Doubled attribute: both expansions submit, and the identical edges dedup
// at graph construction — the assertions below still see exactly 2 edges.
// (A doubled attribute on a *Migrate* impl is a compile error instead: its
// Generation impl would be emitted twice.)
#[migration]
#[migration]
impl MigrateDown for WidgetV1 {
    type From = WidgetV2;
    type On = ();
    fn migrate_down(row: WidgetV2) -> impl IntoRows<Self> {
        WidgetV1 {
            id: row.id,
            name: row.name,
        }
    }
}

#[test]
fn impls_self_register_with_type_derived_color() {
    let graph = MigrationGraph::from_registry().expect("registered graph must validate");
    assert_eq!(graph.edges().len(), 2);

    // Color is derived from the endpoints' generations — no marking.
    let forward = graph
        .edges()
        .iter()
        .find(|e| e.color() == Some(EdgeColor::Forward))
        .unwrap();
    assert_eq!(forward.from[0].version, "WidgetV1");
    assert_eq!(forward.to.version, "WidgetV2");
    let reverse = graph
        .edges()
        .iter()
        .find(|e| e.color() == Some(EdgeColor::Reverse))
        .unwrap();
    assert_eq!(reverse.from[0].version, "WidgetV2");
    assert_eq!(reverse.to.version, "WidgetV1");

    // Generations: the #[root] is 1 automatically; WidgetV2's came from its migration
    // (max(From) + 1) — no number was written for it anywhere.
    assert_eq!(WidgetV1::GENERATION, 1);
    assert_eq!(WidgetV2::GENERATION, 2);

    // #[migration] stamps a token hash on every edge (drift detection).
    assert!(
        graph.edges().iter().all(|e| e.code_hash.len() == 16),
        "hex fnv-1a 64"
    );

    // Full derivation runs on the collected edges.
    assert_eq!(graph.steps().len(), 1);
    assert!(graph.steps()[0].reversible());
    assert_eq!(
        graph.roots().to_vec(),
        vec![typemigrate::table_ref::<WidgetV1>()]
    );
}
