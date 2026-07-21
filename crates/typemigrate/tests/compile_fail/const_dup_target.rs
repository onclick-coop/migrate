//! Database::VALID: two migrations in one atomic step (same source
//! snapshot) targeting the same physical table.

use typemigrate::{IntoRows, Migrate, Table};

#[allow(dead_code)]
#[derive(Table)]
#[root]
#[table = "users"]
struct UserV1 {
    #[key]
    id: i64,
}

#[allow(dead_code)]
#[derive(Table)]
#[generation(after = UserV1)]
#[table = "users"]
struct UserV2a {
    #[key]
    id: i64,
}

#[allow(dead_code)]
#[derive(Table)]
#[generation(after = UserV1)]
#[table = "users"]
struct UserV2b {
    #[key]
    id: i64,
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
