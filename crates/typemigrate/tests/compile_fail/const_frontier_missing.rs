//! Database::VALID catches an incomplete frontier declaration during cargo
//! check: the split produces extras, which the declaration omits.

use typemigrate::{Id, IntoRows, Migrate, Table};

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
#[table = "things"]
struct ThingV1 {
    #[key]
    id: Id<Things>,
}
impl typemigrate::Generation for ThingV1 {
    type After = typemigrate::Root;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "things"]
struct ThingV2 {
    #[key]
    id: Id<Things>,
}
impl typemigrate::Generation for ThingV2 {
    type After = ThingV1;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "extras"]
struct ExtraV1 {
    #[key]
    id: Id<Extras>,
    thing: Id<Things>,
}
impl typemigrate::Generation for ExtraV1 {
    type After = ThingV1;
}

impl Migrate for ThingV2 {
    type From = ThingV1;
    type On = ();
    fn migrate(row: ThingV1) -> impl IntoRows<Self> {
        ThingV2 { id: row.id }
    }
}

impl Migrate for ExtraV1 {
    type From = ThingV1;
    type On = ();
    fn migrate(row: ThingV1) -> impl IntoRows<Self> {
        ExtraV1 {
            id: Id(row.id.0),
            thing: row.id,
        }
    }
}

struct BadDb;
impl typemigrate::Database for BadDb {
    type Backend = typemigrate::Sqlite;
    // ExtraV1 is also a head of the split — and goes undeclared.
    type Tables = (ThingV2,);
    type Migrations = (typemigrate::Up<ThingV2>, typemigrate::Up<ExtraV1>);
}
const _: () = <BadDb as typemigrate::Database>::VALID;

fn main() {}
