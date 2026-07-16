//! const_migrations!: two unrelated chains both claim the physical table
//! "users" — two chain heads, unordered lives of one table.

use typemigrate::{IntoRows, Migrate, Table, const_migrations};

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
struct UserV2 {
    #[key]
    id: i64,
}

#[allow(dead_code)]
#[derive(Table)]
#[root]
#[table = "legacy"]
struct Legacy {
    #[key]
    id: i64,
}

#[allow(dead_code)]
#[derive(Table)]
#[generation(after = Legacy)]
#[table = "users"]
struct UsersRebuilt {
    #[key]
    id: i64,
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

const_migrations! {
    up: [UserV2, UsersRebuilt],
}

fn main() {}
