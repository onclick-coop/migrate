//! #[unique_index] is for composites; a single column is #[unique].

use typemigrate::Table;

#[derive(Table)]
#[table = "things"]
#[unique_index(slug)]
struct Thing {
    #[key]
    id: i64,
    slug: String,
}
impl typemigrate::Generation for Thing {
    type After = typemigrate::Root;
}

fn main() {}
