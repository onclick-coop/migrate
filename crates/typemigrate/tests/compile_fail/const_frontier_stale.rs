//! The const frontier check catches a stale declaration during cargo check:
//! UserV2 is consumed by the V2->V3 migration, so declaring it as the
//! frontier ("migrated but not yet declared" in reverse) cannot compile.

use typemigrate::{Id, IntoRows, Migrate, Table, const_frontier, migration};

pub struct Things;
impl typemigrate::Entity for Things {
    type Raw = i64;
}

#[allow(dead_code)]
#[derive(Table)]
#[root]
#[table = "things"]
struct ThingV1 {
    #[key]
    id: Id<Things>,
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "things"]
struct ThingV2 {
    #[key]
    id: Id<Things>,
}

#[migration]
impl Migrate for ThingV2 {
    type From = ThingV1;
    type On = ();
    fn migrate(row: ThingV1) -> impl IntoRows<Self> {
        ThingV2 { id: row.id }
    }
}

const_frontier! {
    up: [ThingV2],
    frontier: [ThingV1], // stale: ThingV1 is consumed; the head is ThingV2
}

fn main() {}
