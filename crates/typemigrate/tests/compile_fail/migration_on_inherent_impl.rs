//! #[migration] only makes sense on a Migrate/MigrateDown impl — an inherent
//! impl has no edge to register.

use typemigrate::{Table, migration};

#[derive(Table)]
#[table = "things"]
struct Thing {
    #[key]
    id: i64,
}
impl typemigrate::Generation for Thing {
    type After = typemigrate::Root;
    const VALUE: u32 = 1;
}

#[migration]
impl Thing {
    fn helper(&self) {}
}

fn main() {}
