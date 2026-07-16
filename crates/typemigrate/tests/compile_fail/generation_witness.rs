//! A struct cannot declare a generation AND be produced by a #[migration]:
//! the migration already derives it (max of From + 1), so an explicit
//! declaration is over-specification — two `Generation` impls, a coherence
//! error. (This is also how a stale hand-declared number gets caught: the
//! fix is deleting the attribute.)

use typemigrate::{IntoRows, Migrate, Table, migration};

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
#[generation(1)] // over-specified: the #[migration] below already supplies it
#[table = "things"]
struct ThingV3 {
    #[key]
    id: i64,
}

#[migration]
impl Migrate for ThingV3 {
    type From = ThingV2;
    type On = ();
    fn migrate(row: ThingV2) -> impl IntoRows<Self> {
        ThingV3 { id: row.id }
    }
}

fn main() {}
