//! const_migrations!: a fan-in consumed two tables; the down reconstructs
//! only one — reversal is per-step, so partial coverage is rejected.

use typemigrate::{Eq, Grouped, IntoRows, Migrate, MigrateDown, Table, const_migrations};

#[allow(dead_code)]
#[derive(Table)]
#[root]
#[table = "users"]
struct UserV3 {
    #[key]
    id: i64,
}

#[allow(dead_code)]
#[derive(Table)]
#[root]
#[table = "addresses"]
struct Address {
    #[key]
    id: i64,
    user_id: i64,
}

#[allow(dead_code)]
#[derive(Table)]
#[generation(2)]
#[table = "users"]
struct UserV4 {
    #[key]
    id: i64,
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

const_migrations! {
    up: [UserV4],
    down: [UserV3],
}

fn main() {}
