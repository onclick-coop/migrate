//! #[migration] only makes sense on a Migrate/MigrateDown impl — an inherent
//! impl has no edge to register.

use typemigrate::{Table, migration};

#[derive(Table)]
#[generation(1)]
#[table = "things"]
struct Thing {
    #[key]
    id: i64,
}

#[migration]
impl Thing {
    fn helper(&self) {}
}

fn main() {}
