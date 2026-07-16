//! Playground for feeling out the API — now shaped like the frontier-config
//! idea: history is walled off in `mod migrations`, the `pub use` block in
//! the middle is THE config declaring what's live, and `mod app` below can
//! only speak through it.
//!
//! ```bash
//! cargo run -p typemigrate --example playground -- reset   # once: seed at V1
//! cargo run -p typemigrate --example playground            # apply pending + run the app
//! docker exec -it typemigrate-pg psql -U postgres          # then: SET search_path TO playground;
//! ```
//!
//! Done so far: the gateway experiment (UserV3 renamed `shouty_name` ->
//! `display_name`; moving the `User` alias forced `mod app` to catch up),
//! and both frontier ties are wired in `main`. Things to try next:
//! - Move the `User` alias back to `UserV2`: `mod app` breaks first
//!   (gateway); fix the app to use `shouty_name` and the heads check in
//!   `main` still refuses — "migrated but not yet declared", leg 1.
//! - After a fresh `-- reset`, comment out the `up()` call: leg 2 fails
//!   (binary declares UserV3, database sits at UserV1 — deploy skew).
//! - Violate the generation witness: write a `#[migration] impl Migrate for
//!   UserV2 { type From = UserV3; ... }` — `cargo build` itself fails
//!   ("generation witness violated"). Version-level cycles cannot compile.
//! - Write a `MigrateDown` (V3 -> V2), then use the plan_sync block at the
//!   bottom of `main`: pin `UserV2`, watch the plan show what unwinds, run
//!   it, then sync back to heads.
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

use typemigrate::{Entity, MigrationGraph, PgRunner, Table, postgres};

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
/// visible only to this file's root — where the frontier config lives — so
/// `mod app` cannot reach past the aliases. (In a real project this would be
/// its own module or crate and the wall would be airtight; `#[migration]`
/// registration works fine from private modules.)
mod migrations {
    #[allow(unused_imports)]
    use typemigrate::{
        Eq, Generation, Grouped, Id, IntoRows, Migrate, MigrateDown, MigrateError, Table, migration,
    };

    use super::{Books, Users};

    #[derive(Table)]
    #[root] // a chain root: generation 1 automatically, cannot be a Migrate target
    #[table = "users"]
    pub(super) struct UserV1 {
        #[key]
        pub(super) id: Id<Users>,
        pub(super) name: String,
    }

    #[derive(Table)]
    #[table = "users"]
    pub(super) struct UserV2 {
        #[key]
        pub(super) id: Id<Users>,
        pub(super) name: String,
        pub(super) shouty_name: String,
    }

    #[derive(Table)]
    #[table = "users"]
    pub(super) struct UserV3 {
        #[key]
        pub(super) id: Id<Users>,
        pub(super) name: String,
        pub(super) display_name: String,
    }

    #[migration]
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

    #[migration]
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
    #[root] // root of the books chain
    #[table = "books"]
    pub(super) struct BooksV1 {
        #[key]
        pub(super) id: Id<Books>,
        pub(super) name: String,
        pub(super) author: Id<Users>,
    }

    #[derive(Table)]
    #[table = "books"]
    pub(super) struct BooksV2 {
        #[key]
        pub(super) id: Id<Books>,
        pub(super) name: String,
        pub(super) author: Id<Users>,
    }

    #[migration]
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
// THE FRONTIER CONFIG: one place declaring what's live, and the app's only
// gateway to table types. The `as` renames give the app stable names — a
// version bump moves an alias here, and nothing else. Both frontier ties in
// `main` (graph heads + database) take these same aliases as their input.

pub(crate) use migrations::{BooksV2 as Book, UserV3 as User};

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
        PgRunner::new(&mut client).ensure_ledger().unwrap();
        client
            .execute(
                "INSERT INTO _typemigrate_frontier (table_name, version) VALUES ('users', 'UserV1')",
                &[],
            )
            .unwrap();
        println!("reset: users seeded at UserV1");
    }

    // Writing a #[migration] impl above IS the registration.
    let graph = MigrationGraph::from_registry().expect("graph must validate");
    println!(
        "graph: {} edge(s), {} step(s)",
        graph.edges().len(),
        graph.steps().len()
    );

    // THE TIE, leg 1 (CI): the declared frontier — the same aliases the app
    // uses — must be exactly the graph's heads. Catches "migrated but not
    // yet declared": try moving the User alias back to UserV2 and re-run.
    // In a real project this line lives in a unit test.
    //
    // (There is also a cargo-check-time version, `const_frontier!` — but it
    // is for MANIFEST-style projects, where the migration list is already
    // hand-kept and is the single source. This playground is REGISTRY-style
    // (#[migration] + from_registry), which const eval cannot see; adding
    // the macro here would mean a duplicate list that can drift from the
    // real graph. Right check for the style: runtime, against the actual
    // registry. All of these checks are optional assertions — the frontier
    // itself is always derived from the graph, declared or not.)
    graph
        .check_frontier::<(User, Book)>()
        .expect("frontier config is out of date");

    let applied = PgRunner::new(&mut client).up(&graph).unwrap();
    println!("applied {applied} step(s)");

    // THE TIE, leg 2 (runtime): the database's live frontier must match the
    // declaration. In a real project this runs at app startup — it catches
    // an old binary pointed at a newer database before any query decodes
    // against the wrong shape.
    PgRunner::new(&mut client)
        .check_frontier::<(User, Book)>()
        .expect("database frontier does not match this binary's declaration");

    for (table, version) in PgRunner::new(&mut client).frontier().unwrap() {
        println!("frontier: {table} @ {version}");
    }

    println!("app report:");
    app::report(&mut client).unwrap();

    // To play with rollback once you've written a MigrateDown impl: declare
    // the state you want and run the plan. Two spellings:
    //   Target::heads().pin::<migrations::UserV2>()  — partial hold
    //   Target::exactly::<(User, Book)>()            — the frontier config
    //     itself as the target (an old commit's aliases = its era's state)
    //
    // use typemigrate::Target;
    // let plan = PgRunner::new(&mut client)
    //     .plan_sync(&graph, &Target::heads().pin::<migrations::UserV2>())
    //     .unwrap();
    // println!("sync plan: {plan:#?}");
    // PgRunner::new(&mut client).run_sync(&graph, &plan).unwrap();
}
