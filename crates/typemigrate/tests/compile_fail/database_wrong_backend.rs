//! Cross-wiring databases is a type error: a Migrator's connection type is
//! fixed by D::Backend.

use typemigrate::{Database, Id, IntoRows, Migrate, Migrator, Sqlite, Table, Up};

struct Users;
impl typemigrate::Entity for Users {
    type Raw = i64;
}

#[derive(Table)]
#[root]
#[table = "users"]
struct UserV1 {
    #[key]
    id: Id<Users>,
    name: String,
}

#[derive(Table)]
#[generation(after = UserV1)]
#[table = "users"]
struct UserV2 {
    #[key]
    id: Id<Users>,
    display_name: String,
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
    type Tables = (UserV2,);
    type Migrations = (Up<UserV2>,);
}

fn main() {
    let mut client: typemigrate::postgres::Client = unimplemented!();
    // AppDb speaks SQLite; a postgres connection does not fit.
    let _ = Migrator::<AppDb>::new(&mut client);
}
