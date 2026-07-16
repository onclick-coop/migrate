//! Two #[key] fields must be rejected: the DDL would be invalid, and
//! per-column Unique evidence for a composite key would be unsound (no
//! single column is unique on its own).

use typemigrate::Table;

#[derive(Table)]
#[generation(1)]
#[table = "flights"]
struct Flight {
    #[key]
    airline: i64,
    #[key]
    number: i64,
}

fn main() {}
