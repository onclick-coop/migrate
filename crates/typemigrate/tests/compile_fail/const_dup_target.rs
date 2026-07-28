//! Database::VALID: two migrations in one atomic step (same source
//! snapshot) targeting the same physical table.

use typemigrate::{IntoRows, Migrate, Table};

#[allow(dead_code)]
#[derive(Table)]
#[table = "users"]
struct UserV1 {
    #[key]
    id: i64,
}
impl typemigrate::Generation for UserV1 {
    type After = typemigrate::Root;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "users"]
struct UserV2a {
    #[key]
    id: i64,
}
impl typemigrate::Generation for UserV2a {
    type After = UserV1;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "users"]
struct UserV2b {
    #[key]
    id: i64,
}
impl typemigrate::Generation for UserV2b {
    type After = UserV1;
}

impl Migrate for UserV2a {
    type From = UserV1;
    type On = ();
    fn migrate(row: UserV1) -> impl IntoRows<Self> {
        UserV2a { id: row.id }
    }
}

impl Migrate for UserV2b {
    type From = UserV1;
    type On = ();
    fn migrate(row: UserV1) -> impl IntoRows<Self> {
        UserV2b { id: row.id }
    }
}

struct BadDb;
impl typemigrate::Database for BadDb {
    type Backend = typemigrate::Sqlite;
    type Tables = (UserV2a, UserV2b);
    type Migrations = (typemigrate::Up<UserV2a>, typemigrate::Up<UserV2b>);
}
const _: () = <BadDb as typemigrate::Database>::VALID;

fn main() {}
