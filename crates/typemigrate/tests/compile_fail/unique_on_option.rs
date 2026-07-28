//! #[unique] on an Option field is rejected: Postgres UNIQUE permits
//! duplicate NULLs, which would hollow the type-level uniqueness evidence.

use typemigrate::Table;

#[derive(Table)]
#[table = "things"]
struct Thing {
    #[key]
    id: i64,
    #[unique]
    code: Option<String>,
}
impl typemigrate::Generation for Thing {
    type After = typemigrate::Root;
    const VALUE: u32 = 1;
}

fn main() {}
