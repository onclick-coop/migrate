//! Cardinality of `migrate` via its return type.

use crate::error::MigrateError;
use crate::table::Table;

/// Unifies the allowed return types of `migrate`:
///
/// - `Self` — map (exactly one row out)
/// - `Option<Self>` — filter (explicit, greppable row drop)
/// - `Vec<Self>` — flat_map (holds one source row's fan-out, so streaming is
///   preserved)
/// - `Result<_, MigrateError>` around any of the above — abort the step and
///   roll back (first-class data-invariant assertion)
///
/// Coherence notes: the `Result` impls wrap the three concrete shapes rather
/// than a generic `R: IntoRows<T>` — the generic form unifies with the
/// identity impl under rustc's intercrate rules, while the concrete forms are
/// kept disjoint by the occurs check (`T = Result<T, _>` is impossible). And
/// per PLAN.md, no blanket `IntoIterator` impl — if lazy iterators are ever
/// wanted they get a `Rows(iter)` newtype.
pub trait IntoRows<T: Table> {
    fn into_rows(self) -> Result<Vec<T>, MigrateError>;
}

impl<T: Table> IntoRows<T> for T {
    fn into_rows(self) -> Result<Vec<T>, MigrateError> {
        Ok(vec![self])
    }
}

impl<T: Table> IntoRows<T> for Option<T> {
    fn into_rows(self) -> Result<Vec<T>, MigrateError> {
        Ok(self.into_iter().collect())
    }
}

impl<T: Table> IntoRows<T> for Vec<T> {
    fn into_rows(self) -> Result<Vec<T>, MigrateError> {
        Ok(self)
    }
}

impl<T: Table> IntoRows<T> for Result<T, MigrateError> {
    fn into_rows(self) -> Result<Vec<T>, MigrateError> {
        self.map(|row| vec![row])
    }
}

impl<T: Table> IntoRows<T> for Result<Option<T>, MigrateError> {
    fn into_rows(self) -> Result<Vec<T>, MigrateError> {
        Ok(self?.into_iter().collect())
    }
}

impl<T: Table> IntoRows<T> for Result<Vec<T>, MigrateError> {
    fn into_rows(self) -> Result<Vec<T>, MigrateError> {
        self
    }
}
