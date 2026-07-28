//! #[key] on an Option field must be rejected: PRIMARY KEY is implicitly
//! NOT NULL, so the struct could hold a None the database refuses at write
//! time.

use typemigrate::Table;

#[derive(Table)]
#[table = "things"]
struct Thing {
    #[key]
    id: Option<i64>,
}
impl typemigrate::Generation for Thing {
    type After = typemigrate::Root;
    const VALUE: u32 = 1;
}

fn main() {}
