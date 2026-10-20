//! Database::VALID: one VERSION_ID string used with two identities. Two
//! same-named structs in different modules default to the same VERSION_ID;
//! the graph's identity IS that string, so accepting it would conflate two
//! versions (mis-derived roots, steps, and — since direction derives from
//! generation — even edge colors). The fix is `#[version(id = "...")]` on
//! one of them.

use typemigrate::{IntoRows, Migrate, Table};

mod users {
    use super::*;

    #[allow(dead_code)]
    #[derive(Table)]
    #[table = "users"]
    pub struct V1 {
        #[key]
        pub id: i64,
    }
    impl typemigrate::Generation for V1 {
        type After = typemigrate::Root;
    }

    #[allow(dead_code)]
    #[derive(Table)]
    #[table = "users"]
    pub struct Dup {
        #[key]
        pub id: i64,
    }
    impl typemigrate::Generation for Dup {
        type After = V1;
    }

    impl Migrate for Dup {
        type From = V1;
        type On = ();
        fn migrate(row: V1) -> impl IntoRows<Self> {
            Dup { id: row.id }
        }
    }
}

mod orders {
    use super::*;

    // Same VERSION_ID as users::Dup (both default to the struct name),
    // but a different table and generation.
    #[allow(dead_code)]
    #[derive(Table)]
    #[table = "orders"]
    pub struct Dup {
        #[key]
        pub id: i64,
    }
    impl typemigrate::Generation for Dup {
        type After = typemigrate::Root;
    }

    #[allow(dead_code)]
    #[derive(Table)]
    #[table = "orders"]
    pub struct V2 {
        #[key]
        pub id: i64,
    }
    impl typemigrate::Generation for V2 {
        type After = Dup;
    }

    impl Migrate for V2 {
        type From = Dup;
        type On = ();
        fn migrate(row: Dup) -> impl IntoRows<Self> {
            V2 { id: row.id }
        }
    }
}

struct BadDb;
impl typemigrate::Database for BadDb {
    type Backend = typemigrate::Sqlite;
    type Tables = (users::Dup, orders::V2);
    type Migrations = (typemigrate::Up<users::Dup>, typemigrate::Up<orders::V2>);
}
const _: () = <BadDb as typemigrate::Database>::VALID;

fn main() {}
