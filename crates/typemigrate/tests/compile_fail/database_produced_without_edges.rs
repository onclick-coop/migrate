//! The roots-only relaxation stays sound in the other direction: a PRODUCED
//! version (generation > 1) cannot be declared live with no history listed
//! — only roots are heads by position.

use typemigrate::{Database, Generation, Root, Table};

#[derive(Table)]
#[table = "users"]
struct UserV1 {
    #[key]
    id: i64,
}
impl Generation for UserV1 {
    type After = Root;
}

#[derive(Table)]
#[table = "users"]
struct UserV2 {
    #[key]
    id: i64,
}
impl Generation for UserV2 {
    type After = UserV1;
}

struct BadDb;
impl Database for BadDb {
    type Backend = typemigrate::Sqlite;
    // UserV2 is generation 2 — produced — but Migrations lists nothing.
    type Tables = (UserV2,);
    type Migrations = ();
}

const _: () = <BadDb as Database>::VALID;

fn main() {}
