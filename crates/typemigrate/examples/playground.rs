//! Playground for feeling out the API — shaped around the [`Database`]
//! type: history is walled off in `mod migrations`, `PlaygroundDb` in the
//! middle is THE config (frontier + migration list + backend, one nameable
//! identity), and `mod app` below can only speak through the gateway
//! aliases that double as the declared frontier.
//!
//! ```bash
//! cargo run -p typemigrate --example playground -- reset   # once: seed at V1
//! cargo run -p typemigrate --example playground            # apply pending + run the app
//! docker exec -it typemigrate-pg psql -U postgres          # then: SET search_path TO playground;
//! ```
//!
//! Done so far: the gateway experiment (UserV3 renamed `shouty_name` ->
//! `display_name`; moving the `User` alias forced `mod app` to catch up).
//! Things to try next:
//! - Move the `User` alias back to `UserV2`: `mod app` breaks first
//!   (gateway); fix the app to use `shouty_name` and `cargo check` STILL
//!   refuses — `Database::VALID` sees the declared frontier is not the
//!   graph's heads ("migrated but not yet declared").
//! - After a fresh `-- reset`, comment out the `up()` call: the runtime
//!   frontier check fails (binary declares UserV3, database sits at UserV1
//!   — deploy skew).
//! - Violate the generation witness: add `Up<UserV2>` pointing backward
//!   (`impl Migrate for UserV2 { type From = UserV3; ... }`) — `cargo
//!   check` itself fails ("generation witness violated"). Version-level
//!   cycles cannot compile.
//! - Write a `MigrateDown` (V3 -> V2), add `Down<UserV2>` to the list, then
//!   use the sync block at the bottom of `main`: pin `UserV2`, watch the
//!   plan show what unwinds, run it, then sync back to heads.
//! - A split/fan-in with `Grouped`: give books a `pages` table and fold a
//!   page count back in (`type On = Eq<books_v2::id, pages_v3::book_id>` —
//!   note the new table's generation must exceed its parent's, e.g.
//!   `#[generation(3)]`, since it's born mid-history).
//!
//! Sharp edges while playing:
//! - Renaming a version struct after it's in the ledger orphans its history
//!   (that's what `#[version(id = "...")]` is for — or just reset).
//! - If you write a down, run it BEFORE editing the struct it reads: the
//!   binary needs the old shape to decode. It fails loudly if you forget.

use typemigrate::{Database, Entity, Migrator, Postgres, Table, Up, postgres};

// Entities are version-independent and app-facing (they type the ids), so
// they live OUTSIDE the history module.
pub struct Users;
impl Entity for Users {
    type Raw = i64;
}
pub struct Books;
impl Entity for Books {
    type Raw = i64;
}

/// The full migration history. `pub(super)` keeps every version struct
/// visible only to this file's root — where the Database config lives — so
/// `mod app` cannot reach past the aliases. (In a real project this would
/// be its own module or crate and the wall would be airtight.)
///
/// This playground uses the Database's type-level migration list. The
/// alternative is REGISTRY style — `#[migration]` on each impl +
/// `MigrationGraph::from_registry()` — which trades `Database::VALID`
/// (const eval cannot see the linker-section registry) for no hand-kept
/// list and `code_hash` stamping (edited-after-apply drift warnings).
mod migrations {
    #[allow(unused_imports)]
    use typemigrate::{
        Eq, Generation, Grouped, Id, IntoRows, Migrate, MigrateDown, MigrateError, Table,
    };

    use super::{Books, Users};

    #[derive(Table)]
    #[table = "users"]
    pub(super) struct UserV1 {
        #[key]
        pub(super) id: Id<Users>,
        pub(super) name: String,
    }
    impl typemigrate::Generation for UserV1 {
        type After = typemigrate::Root;
    }

    #[derive(Table)]
    #[table = "users"]
    pub(super) struct UserV2 {
        #[key]
        pub(super) id: Id<Users>,
        pub(super) name: String,
        pub(super) shouty_name: String,
    }
    impl typemigrate::Generation for UserV2 {
        type After = UserV1;
    }

    #[derive(Table)]
    #[table = "users"]
    pub(super) struct UserV3 {
        #[key]
        pub(super) id: Id<Users>,
        pub(super) name: String,
        pub(super) display_name: String,
    }
    impl typemigrate::Generation for UserV3 {
        type After = UserV2;
    }

    impl Migrate for UserV3 {
        type From = UserV2;
        type On = ();
        fn migrate(row: Self::From) -> impl IntoRows<Self> {
            UserV3 {
                id: row.id,
                display_name: row.shouty_name,
                name: row.name,
            }
        }
    }

    impl Migrate for UserV2 {
        type From = UserV1;
        type On = ();
        fn migrate(row: Self::From) -> impl IntoRows<Self> {
            UserV2 {
                id: row.id,
                shouty_name: row.name.to_uppercase(),
                name: row.name,
            }
        }
    }

    #[derive(Table)]
    #[table = "books"]
    pub(super) struct BooksV1 {
        #[key]
        pub(super) id: Id<Books>,
        pub(super) name: String,
        pub(super) author: Id<Users>,
    }
    impl typemigrate::Generation for BooksV1 {
        type After = typemigrate::Root;
    }

    #[derive(Table)]
    #[table = "books"]
    pub(super) struct BooksV2 {
        #[key]
        pub(super) id: Id<Books>,
        pub(super) name: String,
        pub(super) author: Id<Users>,
    }
    impl typemigrate::Generation for BooksV2 {
        type After = BooksV1;
    }

    impl Migrate for BooksV2 {
        type From = BooksV1;
        type On = ();
        fn migrate(row: Self::From) -> impl IntoRows<Self> {
            BooksV2 {
                id: row.id,
                author: row.author,
                name: row.name,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// THE CONFIG: one nameable identity for this database — backend, declared
// frontier, migration list, ledger. The gateway aliases give the app stable
// names AND feed `Tables` directly: a version bump moves an alias here, and
// nothing else. `Database::VALID` (forced by `Migrator::new`) checks the
// full graph rules and frontier-equals-heads during cargo check.

pub(crate) use migrations::{BooksV2 as Book, UserV3 as User};

struct PlaygroundDb;
impl Database for PlaygroundDb {
    type Backend = Postgres;
    type Tables = (User, Book);
    type Migrations = (
        Up<migrations::UserV2>,
        Up<migrations::UserV3>,
        Up<migrations::BooksV2>,
    );
}

// ---------------------------------------------------------------------------
// "Application code": speaks only the frontier language. It cannot name
// UserV1 (try it), and if the User alias moves to a version whose fields
// changed, this module stops compiling until it catches up.

mod app {
    use typemigrate::{FromRow, MigrateError, Postgres, postgres};

    use super::{Book, User};

    pub fn report(client: &mut postgres::Client) -> Result<(), MigrateError> {
        // The backend is named at the decode site: the same struct decodes
        // from any backend, so `from_row` alone is ambiguous by design.
        for row in &client.query("SELECT * FROM users ORDER BY id", &[])? {
            let user = <User as FromRow<Postgres>>::from_row(row)?;
            println!("  {} (aka {})", user.display_name, user.name);
        }
        for row in &client.query("SELECT * FROM books ORDER BY id", &[])? {
            let book = <Book as FromRow<Postgres>>::from_row(row)?;
            println!("  book: {} by author {:?}", book.name, book.author);
        }
        Ok(())
    }
}

fn main() {
    let url = "postgres://postgres:typemigrate@localhost:5433/postgres";
    let mut client = postgres::Client::connect(url, postgres::NoTls).unwrap();
    client
        .batch_execute("CREATE SCHEMA IF NOT EXISTS playground; SET search_path TO playground;")
        .unwrap();

    // `-- reset` wipes and re-seeds: a hand-made V1 table with data, adopted
    // by declaring the frontier (the "existing database" story). Adoption is
    // a history concern, so it reaches into `migrations::` — app code never
    // does.
    if std::env::args().nth(1).as_deref() == Some("reset") {
        client
            .batch_execute(
                "DROP SCHEMA playground CASCADE; CREATE SCHEMA playground; \
                 SET search_path TO playground;",
            )
            .unwrap();
        client
            .execute(&migrations::UserV1::schema().create_sql(None), &[])
            .unwrap();
        client
            .execute(
                "INSERT INTO users (id, name) VALUES (1, 'ada'), (2, 'grace'), (3, 'alan')",
                &[],
            )
            .unwrap();
        Migrator::<PlaygroundDb>::new(&mut client)
            .unwrap()
            .ensure_ledger()
            .unwrap();
        client
            .execute(
                "INSERT INTO _typemigrate_frontier (table_name, version) VALUES ('users', 'UserV1')",
                &[],
            )
            .unwrap();
        println!("reset: users seeded at UserV1");
    }

    // Everything comes from PlaygroundDb: `new` forces `Database::VALID`
    // (the compile-time leg — graph rules + frontier-equals-heads already
    // passed during cargo check to even get here), builds and validates
    // the graph, and fixes the ledger prefix. Nothing to cross-wire.
    let mut db = Migrator::<PlaygroundDb>::new(&mut client).unwrap();
    println!(
        "graph: {} edge(s), {} step(s)",
        db.graph().edges().len(),
        db.graph().steps().len()
    );

    let applied = db.up().unwrap();
    println!("applied {applied} step(s)");

    // The runtime frontier leg: the database's live frontier must match the
    // declaration. In a real project this runs at app startup — it catches
    // an old binary pointed at a newer database before any query decodes
    // against the wrong shape.
    db.check_frontier()
        .expect("database frontier does not match this binary's declaration");

    for (table, version) in db.frontier().unwrap() {
        println!("frontier: {table} @ {version}");
    }

    println!("app report:");
    app::report(&mut client).unwrap();

    // To play with rollback once you've written a MigrateDown impl (and
    // added Down<..> to the list): declare the state you want and run the
    // plan. Two spellings:
    //   Target::heads().pin::<migrations::UserV2>()  — partial hold
    //   db.plan_sync_to_declared()                   — the Database's own
    //     declaration as the target (an old commit's Db = its era's state)
    //
    // use typemigrate::Target;
    // let plan = db
    //     .plan_sync(&Target::heads().pin::<migrations::UserV2>())
    //     .unwrap();
    // println!("sync plan: {plan:#?}");
    // db.run_sync(&plan).unwrap();
}
