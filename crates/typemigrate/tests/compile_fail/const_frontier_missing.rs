//! The const frontier check catches an incomplete declaration during cargo
//! check: the split produces addresses, which the declaration omits.

use typemigrate::{Id, IntoRows, Migrate, Table, const_frontier, migration};

pub struct Things;
impl typemigrate::Entity for Things {
    type Raw = i64;
}
pub struct Extras;
impl typemigrate::Entity for Extras {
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
#[table = "extras"]
struct ExtraV1 {
    #[key]
    id: Id<Extras>,
    thing: Id<Things>,
}

#[migration]
impl Migrate for ExtraV1 {
    type From = ThingV1;
    type On = ();
    fn migrate(row: ThingV1) -> impl IntoRows<Self> {
        ExtraV1 { id: Id(row.id.0), thing: row.id }
    }
}

const_frontier! {
    up: [ExtraV1],
    frontier: [], // ExtraV1 is a head and goes undeclared
}

fn main() {}
