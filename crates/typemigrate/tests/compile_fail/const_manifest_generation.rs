//! const_migrations!: the generation witness at cargo-check time for
//! manifest-style code — a backward "forward" migration cannot validate.
//! (This upgrades the manifest path from the post-monomorphization inline
//! const in MigrationEdge::forward, which cargo check cannot see.)

use typemigrate::{IntoRows, Migrate, Table, const_migrations};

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

const_migrations! {
    up: [ThingV1],
}

fn main() {}
