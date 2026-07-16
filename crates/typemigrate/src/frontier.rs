//! Declared frontiers: a tuple of version structs naming what the
//! application believes is live. The same aliases that gate app code
//! (`pub use migrations::UserV3 as User;`) plug in here, tying the gateway
//! to reality on two legs:
//!
//! - [`MigrationGraph::check_frontier`](crate::MigrationGraph::check_frontier):
//!   declaration == the graph's derived heads (CI leg — catches "migrated
//!   but not yet declared").
//! - [`Runner::check_frontier`](crate::Runner::check_frontier): declaration
//!   == the database's live frontier (runtime leg — catches deploy skew,
//!   e.g. an old binary against a newer database).

use std::collections::HashMap;

use crate::source::{TableRef, table_ref};
use crate::table::Table;

/// A declared set of live version structs. Implemented for tuples of
/// [`Table`] types up to arity 16: `(User,)`, `(User, Book)`, ...
pub trait Frontier {
    /// The declared tables, as a const — usable in const evaluation.
    const TABLES: &'static [TableRef];

    fn tables() -> Vec<TableRef> {
        Self::TABLES.to_vec()
    }
}

macro_rules! impl_frontier {
    ($($t:ident),+) => {
        impl<$($t: Table),+> Frontier for ($($t,)+) {
            const TABLES: &'static [TableRef] = &[$(table_ref::<$t>()),+];
        }
    };
}

impl_frontier!(A);
impl_frontier!(A, B);
impl_frontier!(A, B, C);
impl_frontier!(A, B, C, D);
impl_frontier!(A, B, C, D, E);
impl_frontier!(A, B, C, D, E, F);
impl_frontier!(A, B, C, D, E, F, G);
impl_frontier!(A, B, C, D, E, F, G, H);
impl_frontier!(A, B, C, D, E, F, G, H, I);
impl_frontier!(A, B, C, D, E, F, G, H, I, J);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P);

/// The const-evaluated heads check behind [`const_frontier!`](crate::const_frontier):
/// a version is a head iff no forward edge consumes it — no step machinery
/// needed, so this runs in CTFE over the manifest's edge data. Requires the
/// manifest style (const eval runs before linking, so the inventory registry
/// is invisible to it); registry users keep the runtime
/// `MigrationGraph::check_frontier` in a test. Const-panic messages are
/// literal-only (they can't name the culprit) — the runtime check remains
/// the diagnostic-quality authority; this is the earlier net.
pub const fn check_frontier_const(
    edge_sources: &[&[TableRef]],
    edge_targets: &[TableRef],
    declared: &[TableRef],
) {
    const fn str_eq(a: &str, b: &str) -> bool {
        let (a, b) = (a.as_bytes(), b.as_bytes());
        if a.len() != b.len() {
            return false;
        }
        let mut i = 0;
        while i < a.len() {
            if a[i] != b[i] {
                return false;
            }
            i += 1;
        }
        true
    }
    const fn consumed(version: &str, edge_sources: &[&[TableRef]]) -> bool {
        let mut i = 0;
        while i < edge_sources.len() {
            let mut j = 0;
            while j < edge_sources[i].len() {
                if str_eq(edge_sources[i][j].version, version) {
                    return true;
                }
                j += 1;
            }
            i += 1;
        }
        false
    }
    const fn among(version: &str, list: &[TableRef]) -> bool {
        let mut i = 0;
        while i < list.len() {
            if str_eq(list[i].version, version) {
                return true;
            }
            i += 1;
        }
        false
    }

    let mut d = 0;
    while d < declared.len() {
        let pin = &declared[d];
        assert!(
            among(pin.version, edge_targets) || consumed(pin.version, edge_sources),
            "declared frontier names a version that no listed migration mentions"
        );
        assert!(
            !consumed(pin.version, edge_sources),
            "declared frontier pins a version that a listed migration consumes — not a head"
        );
        d += 1;
    }
    let mut t = 0;
    while t < edge_targets.len() {
        if !consumed(edge_targets[t].version, edge_sources) {
            assert!(
                among(edge_targets[t].version, declared),
                "a migration head is missing from the declared frontier"
            );
        }
        t += 1;
    }
}

/// The frontier-config tie at *const* time: given the manifest's forward
/// migration list, assert the declared frontier is exactly the graph's
/// heads — evaluated during `cargo check`, before any test or database.
///
/// ```ignore
/// typemigrate::const_frontier! {
///     up: [UserV2, UserV3, Address],
///     frontier: [UserV3, Address],
/// }
/// ```
#[macro_export]
macro_rules! const_frontier {
    ( up: [ $($m:ty),* $(,)? ], frontier: [ $($f:ty),* $(,)? ] $(,)? ) => {
        const _: () = {
            const EDGE_SOURCES: &[&[$crate::TableRef]] =
                &[$( <<$m as $crate::Migrate>::From as $crate::Source>::TABLES ),*];
            const EDGE_TARGETS: &[$crate::TableRef] = &[$( $crate::table_ref::<$m>() ),*];
            const DECLARED: &[$crate::TableRef] = &[$( $crate::table_ref::<$f>() ),*];
            $crate::frontier::check_frontier_const(EDGE_SOURCES, EDGE_TARGETS, DECLARED);
        };
    };
}

/// Compare a declared frontier against an actual (table -> version) map.
/// `None` when they agree; otherwise a human-readable diff naming every
/// discrepancy, with `actual_label` describing what was compared against
/// ("the graph's heads", "the database frontier").
pub(crate) fn diff_frontier(
    declared: &[TableRef],
    actual: &HashMap<String, String>,
    actual_label: &str,
) -> Option<String> {
    let mut problems: Vec<String> = Vec::new();

    for (i, decl) in declared.iter().enumerate() {
        if declared[..i].iter().any(|d| d.table == decl.table) {
            problems.push(format!("table `{}` is declared more than once", decl.table));
            continue;
        }
        match actual.get(decl.table) {
            None => problems.push(format!(
                "`{}` is declared (at `{}`) but {actual_label} has no such table",
                decl.table, decl.version
            )),
            Some(actual_version) if actual_version != decl.version => problems.push(format!(
                "`{}` is declared at `{}` but {actual_label} has `{actual_version}`",
                decl.table, decl.version
            )),
            Some(_) => {}
        }
    }

    let mut undeclared: Vec<(&String, &String)> = actual
        .iter()
        .filter(|(table, _)| !declared.iter().any(|d| d.table == table.as_str()))
        .collect();
    undeclared.sort();
    for (table, version) in undeclared {
        problems.push(format!(
            "`{table}` (at `{version}`) is live in {actual_label} but not declared"
        ));
    }

    if problems.is_empty() {
        None
    } else {
        Some(problems.join("; "))
    }
}
