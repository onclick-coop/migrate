//! A cyclic `After` chain is a cyclic constant — rustc rejects it outright
//! (the ground truth behind "version-level cycles cannot compile").

use typemigrate::{Generation, Table};

#[derive(Table)]
#[table = "things"]
struct ThingV1 {
    #[key]
    id: i64,
}
impl Generation for ThingV1 {
    type After = ThingV2;
}

#[derive(Table)]
#[table = "things"]
struct ThingV2 {
    #[key]
    id: i64,
}
impl Generation for ThingV2 {
    type After = ThingV1;
}

fn main() {}
