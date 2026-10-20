//! Database::VALID: the consumption face of the negation identity — a
//! split produced two tables, but the down rebuilds the source from one of
//! them alone. The unread target would be dropped in the down swap without
//! any body seeing its rows; structural loss is never silent, so the down
//! must READ every version the step produced (and may then discard rows
//! explicitly in its body).

use typemigrate::{IntoRows, Migrate, MigrateDown, Table};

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
#[table = "addresses"]
struct Address {
    #[key]
    id: i64,
}
impl typemigrate::Generation for Address {
    type After = UserV1;
}

impl Migrate for UserV2 {
    type From = UserV1;
    type On = ();
    fn migrate(user: UserV1) -> impl IntoRows<Self> {
        UserV2 { id: user.id }
    }
}

impl Migrate for Address {
    type From = UserV1;
    type On = ();
    fn migrate(user: UserV1) -> impl IntoRows<Self> {
        Address { id: user.id }
    }
}

// Rebuilds UserV1 from UserV2 alone: Address is produced by the same step
// but never read back.
impl MigrateDown for UserV1 {
    type From = UserV2;
    type On = ();
    fn migrate_down(user: UserV2) -> impl IntoRows<Self> {
        UserV1 { id: user.id }
    }
}

struct BadDb;
impl typemigrate::Database for BadDb {
    type Backend = typemigrate::Sqlite;
    type Tables = (UserV2, Address);
    type Migrations = (
        typemigrate::Up<UserV2>,
        typemigrate::Up<Address>,
        typemigrate::Down<UserV1>,
    );
}
const _: () = <BadDb as typemigrate::Database>::VALID;

fn main() {}
