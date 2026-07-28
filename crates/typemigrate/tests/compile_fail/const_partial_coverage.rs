//! Database::VALID: a fan-in consumed two tables; the down reconstructs
//! only one — reversal is per-step, so partial coverage is rejected.

use typemigrate::{Eq, Grouped, IntoRows, Migrate, MigrateDown, Table};

#[allow(dead_code)]
#[derive(Table)]
#[table = "users"]
struct UserV3 {
    #[key]
    id: i64,
}
impl typemigrate::Generation for UserV3 {
    type After = typemigrate::Root;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "addresses"]
struct Address {
    #[key]
    id: i64,
    user_id: i64,
}
impl typemigrate::Generation for Address {
    type After = typemigrate::Root;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "users"]
struct UserV4 {
    #[key]
    id: i64,
}
impl typemigrate::Generation for UserV4 {
    type After = typemigrate::Root;
    const VALUE: u32 = 2;
}

impl Migrate for UserV4 {
    type From = Grouped<UserV3, Address>;
    type On = Eq<user_v3::id, address::user_id>;
    fn migrate(group: Grouped<UserV3, Address>) -> impl IntoRows<Self> {
        match group {
            Grouped::Matched(user, _) => Some(UserV4 { id: user.id }),
            Grouped::Orphans(_) => None,
        }
    }
}

// Rebuilds UserV3, but nothing rebuilds Address.
impl MigrateDown for UserV3 {
    type From = UserV4;
    type On = ();
    fn migrate_down(row: UserV4) -> impl IntoRows<Self> {
        UserV3 { id: row.id }
    }
}

struct BadDb;
impl typemigrate::Database for BadDb {
    type Backend = typemigrate::Sqlite;
    type Tables = (UserV4,);
    type Migrations = (typemigrate::Up<UserV4>, typemigrate::Down<UserV3>);
}
const _: () = <BadDb as typemigrate::Database>::VALID;

fn main() {}
