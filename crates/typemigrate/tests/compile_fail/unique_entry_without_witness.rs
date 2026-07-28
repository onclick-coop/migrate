//! `IndexDef::unique`'s bound is the atomicity tie: a manual TableIndexes
//! impl cannot declare a UNIQUE entry without the UniqueColumns witness
//! (which is what grants the tuple its join-driver evidence).

use typemigrate::{IndexDef, Table, TableIndexes};

#[derive(Table)]
#[table = "things"]
#[indexes]
struct Thing {
    #[key]
    id: i64,
    a: i64,
    b: i64,
}
impl typemigrate::Generation for Thing {
    type After = typemigrate::Root;
}

impl TableIndexes for Thing {
    const INDEXES: &'static [IndexDef] =
        &[IndexDef::unique::<Thing, (thing::a, thing::b)>()];
}

fn main() {}
