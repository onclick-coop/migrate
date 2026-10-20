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
/// [`Table`] types up to arity 32: `(User,)`, `(User, Book)`, ...
pub trait Frontier {
    /// The declared tables, as a const — usable in const evaluation. Each
    /// ref carries its generation; generation 1 identifies a ROOT (by the
    /// sentinel arithmetic), which is how a zero-migration schema proves
    /// its tables are live heads: edges prove roots by consumption; the
    /// declaration proves them by position.
    const TABLES: &'static [TableRef];

    fn tables() -> Vec<TableRef> {
        Self::TABLES.to_vec()
    }

    /// Schema constructors parallel to [`Frontier::TABLES`] — the second
    /// channel (besides edges) through which the runner can learn a root's
    /// shape, so un-migrated roots are creatable at genesis.
    fn schemas() -> Vec<fn() -> crate::table::Schema>;
}

macro_rules! impl_frontier {
    ($($t:ident),+) => {
        impl<$($t: Table),+> Frontier for ($($t,)+) {
            const TABLES: &'static [TableRef] = &[$(table_ref::<$t>()),+];
            fn schemas() -> Vec<fn() -> crate::table::Schema> {
                vec![$(<$t as Table>::schema),+]
            }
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
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z, A1);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z, A1, B1);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z, A1, B1, C1);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z, A1, B1, C1, D1);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z, A1, B1, C1, D1, E1);
impl_frontier!(A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z, A1, B1, C1, D1, E1, F1);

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
