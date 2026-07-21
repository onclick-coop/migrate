//! Database::VALID: the generation witness at cargo-check time for
//! list-style code — a backward "forward" migration cannot validate.
//! (This upgrades the list path from the post-monomorphization inline
//! const in MigrationEdge::forward, which cargo check cannot see.)

use typemigrate::{IntoRows, Migrate, Table};

#[allow(dead_code)]
#[derive(Table)]
#[generation(2)]
#[table = "things"]
struct ThingV2 {
    #[key]
    id: i64,
}

#[allow(dead_code)]
#[derive(Table)]
#[generation(1)]
#[table = "things"]
struct ThingV1 {
    #[key]
    id: i64,
}

impl Migrate for ThingV1 {
    type From = ThingV2;
    type On = ();
    fn migrate(row: ThingV2) -> impl IntoRows<Self> {
        ThingV1 { id: row.id }
    }
}

struct BadDb;
impl typemigrate::Database for BadDb {
    type Backend = typemigrate::Sqlite;
    type Tables = (ThingV1,);
    type Migrations = (typemigrate::Up<ThingV1>,);
}
const _: () = <BadDb as typemigrate::Database>::VALID;

fn main() {}
