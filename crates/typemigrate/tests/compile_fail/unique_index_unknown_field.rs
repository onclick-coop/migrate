//! #[unique_index] field names are checked at expansion.

use typemigrate::Table;

#[derive(Table)]
#[table = "things"]
#[unique_index(org_id, emial)]
struct Thing {
    #[key]
    id: i64,
    org_id: i64,
    email: String,
}
impl typemigrate::Generation for Thing {
    type After = typemigrate::Root;
}

fn main() {}
