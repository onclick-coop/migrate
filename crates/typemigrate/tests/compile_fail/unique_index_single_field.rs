//! #[unique_index] is for composites; a single column is #[unique].

use typemigrate::Table;

#[derive(Table)]
#[root]
#[table = "things"]
#[unique_index(slug)]
struct Thing {
    #[key]
    id: i64,
    slug: String,
}

fn main() {}
