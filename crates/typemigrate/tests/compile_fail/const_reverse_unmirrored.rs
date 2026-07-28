//! Database::VALID: a reverse migration whose target no forward step
//! consumes — there is nothing for it to mirror.

use typemigrate::{IntoRows, Migrate, MigrateDown, Table};

#[allow(dead_code)]
#[derive(Table)]
#[table = "things"]
struct ThingV1 {
    #[key]
    id: i64,
}
impl typemigrate::Generation for ThingV1 {
    type After = typemigrate::Root;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "things"]
struct ThingV2 {
    #[key]
    id: i64,
}
impl typemigrate::Generation for ThingV2 {
    type After = ThingV1;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "orphaned"]
struct Orphaned {
    #[key]
    id: i64,
}
impl typemigrate::Generation for Orphaned {
    type After = typemigrate::Root;
    const VALUE: u32 = 1;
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

struct BadDb;
impl typemigrate::Database for BadDb {
    type Backend = typemigrate::Sqlite;
    type Tables = (ThingV2,);
    type Migrations = (typemigrate::Up<ThingV2>, typemigrate::Down<Orphaned>);
}
const _: () = <BadDb as typemigrate::Database>::VALID;

fn main() {}
