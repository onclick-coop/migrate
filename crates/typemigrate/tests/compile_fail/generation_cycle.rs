//! A migration cycle makes the derived generations mutually recursive
//! constants, which rustc rejects — version-level cycles cannot compile.

use typemigrate::{IntoRows, Migrate, Table, migration};

#[allow(dead_code)]
#[derive(Table)]
#[table = "things"]
struct ThingA {
    #[key]
    id: i64,
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "things"]
struct ThingB {
    #[key]
    id: i64,
}

#[migration]
impl Migrate for ThingB {
    type From = ThingA;
    type On = ();
    fn migrate(row: ThingA) -> impl IntoRows<Self> {
        ThingB { id: row.id }
    }
}

#[migration]
impl Migrate for ThingA {
    type From = ThingB;
    type On = ();
    fn migrate(row: ThingB) -> impl IntoRows<Self> {
        ThingA { id: row.id }
    }
}

fn main() {}
