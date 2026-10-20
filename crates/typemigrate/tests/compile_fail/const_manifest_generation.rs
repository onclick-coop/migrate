//! Database::VALID: a backward "forward" migration cannot validate at
//! cargo-check time. With edge direction derived from the endpoints'
//! generations, the edge classifies as REVERSE and fails the mirror rules
//! (no forward step to walk down). (This upgrades the list path from the
//! post-monomorphization inline const in MigrationEdge::forward, which
//! cargo check cannot see.)

use typemigrate::{IntoRows, Migrate, Table};

#[allow(dead_code)]
#[derive(Table)]
#[table = "things"]
struct ThingV2 {
    #[key]
    id: i64,
}
impl typemigrate::Generation for ThingV2 {
    type After = typemigrate::Root;
    const VALUE: u32 = 2;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "things"]
struct ThingV1 {
    #[key]
    id: i64,
}
impl typemigrate::Generation for ThingV1 {
    type After = typemigrate::Root;
    const VALUE: u32 = 1;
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
