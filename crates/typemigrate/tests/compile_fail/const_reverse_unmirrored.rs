//! const_migrations!: a reverse migration whose target no forward step
//! consumes — there is nothing for it to mirror.

use typemigrate::{IntoRows, Migrate, MigrateDown, Table, const_migrations};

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

#[allow(dead_code)]
#[derive(Table)]
#[generation(1)]
#[table = "orphaned"]
struct Orphaned {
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

// Nothing consumes Orphaned, so this down mirrors no forward step.
impl MigrateDown for Orphaned {
    type From = ThingV2;
    type On = ();
    fn migrate_down(row: ThingV2) -> impl IntoRows<Self> {
        Orphaned { id: row.id }
    }
}

const_migrations! {
    up: [ThingV2],
    down: [Orphaned],
}

fn main() {}
