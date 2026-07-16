//! #[unique] on an Option field is rejected: Postgres UNIQUE permits
//! duplicate NULLs, which would hollow the type-level uniqueness evidence.

use typemigrate::Table;

#[derive(Table)]
#[generation(1)]
#[table = "things"]
struct Thing {
    #[key]
    id: i64,
    #[unique]
    code: Option<String>,
}

fn main() {}
