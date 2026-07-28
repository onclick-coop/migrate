//! Database::VALID is the unskippable const tripwire: a declared frontier
//! that is not the graph's heads fails in const evaluation.

use typemigrate::{Database, Id, IntoRows, Migrate, Sqlite, Table, Up};

struct Users;
impl typemigrate::Entity for Users {
    type Raw = i64;
}

#[derive(Table)]
#[table = "users"]
struct UserV1 {
    #[key]
    id: Id<Users>,
    name: String,
}
impl typemigrate::Generation for UserV1 {
    type After = typemigrate::Root;
}

#[derive(Table)]
#[table = "users"]
struct UserV2 {
    #[key]
    id: Id<Users>,
    display_name: String,
}
impl typemigrate::Generation for UserV2 {
    type After = UserV1;
}

impl Migrate for UserV2 {
    type From = UserV1;
    type On = ();
    fn migrate(user: UserV1) -> impl IntoRows<Self> {
        UserV2 {
            id: user.id,
            display_name: user.name,
        }
    }
}

struct AppDb;
impl Database for AppDb {
    type Backend = Sqlite;
    // WRONG: UserV1 is consumed by the graph; the head is UserV2.
    type Tables = (UserV1,);
    type Migrations = (Up<UserV2>,);
}

const _: () = <AppDb as Database>::VALID;

fn main() {}
