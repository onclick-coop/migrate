//! Database::VALID: two unrelated chains both claim the physical table
//! "users" — two chain heads, unordered lives of one table.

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
struct UserV2 {
    #[key]
    id: i64,
}
impl typemigrate::Generation for UserV2 {
    type After = UserV1;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "legacy"]
struct Legacy {
    #[key]
    id: i64,
}
impl typemigrate::Generation for Legacy {
    type After = typemigrate::Root;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "users"]
struct UsersRebuilt {
    #[key]
    id: i64,
}
impl typemigrate::Generation for UsersRebuilt {
    type After = Legacy;
}

impl Migrate for UserV2 {
    type From = UserV1;
    type On = ();
    fn migrate(row: UserV1) -> impl IntoRows<Self> {
        UserV2 { id: row.id }
    }
}

impl Migrate for UsersRebuilt {
    type From = Legacy;
    type On = ();
    fn migrate(row: Legacy) -> impl IntoRows<Self> {
        UsersRebuilt { id: row.id }
    }
}

struct BadDb;
impl typemigrate::Database for BadDb {
    type Backend = typemigrate::Sqlite;
    type Tables = (UserV2, UsersRebuilt);
    type Migrations = (typemigrate::Up<UserV2>, typemigrate::Up<UsersRebuilt>);
}
const _: () = <BadDb as typemigrate::Database>::VALID;

fn main() {}
