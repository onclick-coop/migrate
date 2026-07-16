//! const_migrations!: a version produced twice (here: the same migration
//! listed twice — CTFE cannot observe type identity to dedup, so duplicates
//! are an error at check time).

use typemigrate::{IntoRows, Migrate, Table, const_migrations};

#[allow(dead_code)]
#[derive(Table)]
#[root]
#[table = "things"]
struct ThingV1 {
    #[key]
    id: i64,
}

#[allow(dead_code)]
#[derive(Table)]
#[generation(after = ThingV1)]
#[table = "things"]
struct ThingV2 {
    #[key]
    id: i64,
}

impl Migrate for ThingV2 {
    type From = ThingV1;
    type On = ();
    fn migrate(row: ThingV1) -> impl IntoRows<Self> {
        ThingV2 { id: row.id }
    }
}

const_migrations! {
    up: [ThingV2, ThingV2],
}

fn main() {}
