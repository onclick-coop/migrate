//! A default value whose Rust type doesn't fit the column's SQL type fails
//! at cargo check — the promotion the Rust-value form buys over raw SQL
//! (which would only fail at CREATE TABLE, at runtime).

use typemigrate::Table;

#[derive(Table)]
#[generation(1)]
#[table = "things"]
struct Thing {
    #[key]
    id: i64,
    #[default(42)]
    label: String,
}

fn main() {}
