//! Database::VALID: a version produced twice (here: the same migration
//! listed twice — CTFE cannot observe type identity to dedup, so duplicates
//! are an error at check time).

use typemigrate::{IntoRows, Migrate, Table};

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

impl Migrate for ThingV2 {
    type From = ThingV1;
    type On = ();
    fn migrate(row: ThingV1) -> impl IntoRows<Self> {
        ThingV2 { id: row.id }
    }
}

struct BadDb;
impl typemigrate::Database for BadDb {
    type Backend = typemigrate::Sqlite;
    type Tables = (ThingV2,);
    type Migrations = (typemigrate::Up<ThingV2>, typemigrate::Up<ThingV2>);
}
const _: () = <BadDb as typemigrate::Database>::VALID;

fn main() {}
