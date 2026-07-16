//! The migration traits: one impl = one edge in the 2-colored graph.

use crate::column::JoinSpec;
use crate::rows::IntoRows;
use crate::source::Source;
use crate::table::Table;

/// A forward migration: how rows of `Self` are produced from the previous
/// version(s). Implemented on the **destination** struct; source table(s) are
/// inferred from `From`, the destination from `Self::NAME` — there is no
/// `into_table()`/sink call anywhere.
///
/// Bodies are plain Rust over one source row (or one [`Grouped`] group) at a
/// time — pure functions, unit-testable without a database. The runner owns
/// all streaming; `migrate` can never observe a whole table.
///
/// [`Grouped`]: crate::source::Grouped
/// The `Origin = Produced` bound makes producing a root a type error: a
/// `#[root]` table is by definition not born from a migration. (Downs are
/// exempt — roots are legitimate *down* targets.)
pub trait Migrate: Table<Origin = crate::table::Produced> {
    /// A single version struct, or `Grouped<A, B>` for a total group join.
    type From: Source;

    /// Join declaration: `()` for single sources,
    /// `Eq<driver::col, child::col>` for `Grouped` sources.
    type On: JoinSpec<Self::From>;

    fn migrate(row: Self::From) -> impl IntoRows<Self>;
}

/// A reverse (down) migration: how rows of `Self` are reconstructed from the
/// version(s) that superseded it.
///
/// Design note (settled at scaffold time): downs are a *separate trait*, not
/// a `#[migration(down)]`-marked second `Migrate` impl — Rust allows only one
/// impl of a trait per type, and a struct like `UserV2` needs both a forward
/// impl (`From = UserV1`) and a down impl (`From = UserV3`). A pleasant
/// consequence: edge color is now fully type-derived (`Migrate` = forward,
/// `MigrateDown` = reverse); no attribute marking is needed. The invariants
/// stand: each color class must be a DAG, and every reverse edge must mirror
/// a forward edge (graph validation).
/// The method is named `migrate_down` (not `migrate`) so that a struct
/// implementing both traits can still call `X::migrate(..)` unambiguously.
pub trait MigrateDown: Table {
    type From: Source;
    type On: JoinSpec<Self::From>;

    fn migrate_down(row: Self::From) -> impl IntoRows<Self>;
}
