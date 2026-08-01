//! The `Database` layer: two databases in one binary, distinct types,
//! nothing to cross-wire. Each `Migrator<D>` gets its graph, frontier
//! check, and ledger prefix from `D` alone — `up()` takes no graph,
//! `check_frontier()` takes no tuple, and the connection type is fixed by
//! `D::Backend`. `Database::VALID` (full const graph validation +
//! frontier-equals-heads) is forced by `Migrator::new`, so an invalid
//! database cannot compile past it.

use typemigrate::{
    Backend, Database, Down, DownTo, Id, IntoRows, Migrate, MigrateDown, Migrator, Sqlite,
    SqliteRunner, Table, Up, rusqlite,
};

// ---- database one: the app ----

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

impl MigrateDown for UserV1 {
    type From = UserV2;
    type On = ();
    fn migrate_down(user: UserV2) -> impl IntoRows<Self> {
        UserV1 {
            id: user.id,
            name: user.display_name,
        }
    }
}

struct AppDb;
impl Database for AppDb {
    type Backend = Sqlite;
    type Tables = (UserV2,);
    type Migrations = (Up<UserV2>, Down<UserV1>);
}

// ---- database two: an audit store, own prefix, own tables ----

#[derive(Table)]
#[table = "events"]
struct EventV1 {
    #[key]
    id: i64,
    what: String,
}
impl typemigrate::Generation for EventV1 {
    type After = typemigrate::Root;
}

#[derive(Table)]
#[table = "events"]
struct EventV2 {
    #[key]
    id: i64,
    what: String,
    source: String,
}
impl typemigrate::Generation for EventV2 {
    type After = EventV1;
}

impl Migrate for EventV2 {
    type From = EventV1;
    type On = ();
    fn migrate(event: EventV1) -> impl IntoRows<Self> {
        EventV2 {
            id: event.id,
            what: event.what,
            source: "unknown".to_string(),
        }
    }
}

struct AuditDb;
impl Database for AuditDb {
    type Backend = Sqlite;
    type Tables = (EventV2,);
    // Nested list: groups compose, so manifests scale past one tuple.
    type Migrations = ((Up<EventV2>,),);
    const LEDGER_PREFIX: &'static str = "_audit";
}

#[test]
fn two_databases_coexist_without_cross_wiring() {
    let mut app_conn = rusqlite::Connection::open_in_memory().unwrap();
    let mut audit_conn = rusqlite::Connection::open_in_memory().unwrap();

    // Genesis + migrate, no graph/frontier/prefix arguments anywhere.
    let mut app = Migrator::<AppDb>::new(&mut app_conn).unwrap();
    assert_eq!(app.up().unwrap(), 1);
    app.check_frontier().unwrap();
    assert!(app.plan_sync_to_declared().unwrap().is_empty());

    let mut audit = Migrator::<AuditDb>::new(&mut audit_conn).unwrap();
    assert_eq!(audit.up().unwrap(), 1);
    audit.check_frontier().unwrap();

    // Isolated: each database has only its own frontier, under its own
    // ledger prefix.
    let app_frontier = Migrator::<AppDb>::new(&mut app_conn)
        .unwrap()
        .frontier()
        .unwrap();
    assert_eq!(
        app_frontier.get("users").map(String::as_str),
        Some("UserV2")
    );
    assert_eq!(app_frontier.get("events"), None);

    let ledger: i64 = audit_conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '_audit%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(ledger >= 2, "audit ledger lives under its own prefix");
    let default_ledger: i64 = audit_conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '_typemigrate%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        default_ledger, 0,
        "no default-prefix tables in the audit db"
    );
}

#[test]
fn migrator_down_works_through_the_database() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    // Adopt with data so the down has something to restore.
    SqliteRunner::new(&mut conn).ensure_ledger().unwrap();
    conn.execute_batch(&format!(
        "{};
         INSERT INTO _typemigrate_frontier (table_name, version) VALUES ('users', 'UserV1');
         INSERT INTO users (id, name) VALUES (1, 'ada');",
        <Sqlite as Backend>::create_table_sql(&UserV1::schema(), None, &[])
    ))
    .unwrap();

    let mut db = Migrator::<AppDb>::new(&mut conn).unwrap();
    assert_eq!(db.up().unwrap(), 1);
    let plan = db.plan_down(DownTo::LastRun).unwrap();
    assert_eq!(db.run_down(&plan).unwrap(), 1);

    let name: String = conn
        .query_row("SELECT name FROM users WHERE id = 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(name, "ada");
}

// ---- the zero-migration (roots-only) schema: first-class from day one ----

#[derive(Table)]
#[table = "widgets"]
struct Widget {
    #[key]
    id: i64,
    label: String,
}
impl typemigrate::Generation for Widget {
    type After = typemigrate::Root;
}

#[derive(Table)]
#[table = "gadgets"]
struct Gadget {
    #[key]
    id: i64,
    kind: String,
}
impl typemigrate::Generation for Gadget {
    type After = typemigrate::Root;
}

/// A brand-new schema: two roots, zero migrations. Live heads by POSITION
/// (generation 1), not by edge — Database::VALID accepts it, and genesis
/// creates the tables from the declared schemas.
struct FreshDb;
impl Database for FreshDb {
    type Backend = Sqlite;
    type Tables = (Widget, Gadget);
    type Migrations = ();
}

#[derive(Table)]
#[table = "widgets"]
struct WidgetV2 {
    #[key]
    id: i64,
    label: String,
    stars: i64,
}
impl typemigrate::Generation for WidgetV2 {
    type After = Widget;
}

impl Migrate for WidgetV2 {
    type From = Widget;
    type On = ();
    fn migrate(w: Widget) -> impl IntoRows<Self> {
        WidgetV2 {
            id: w.id,
            label: w.label,
            stars: 0,
        }
    }
}

/// The same schema after its first real migration lands: the widget root
/// silently transitions from declaration-proven to consumption-proven.
struct GrownDb;
impl Database for GrownDb {
    type Backend = Sqlite;
    type Tables = (WidgetV2, Gadget);
    type Migrations = (Up<WidgetV2>,);
}

#[test]
fn zero_migration_schema_is_first_class() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();

    let mut db = Migrator::<FreshDb>::new(&mut conn).unwrap();
    assert_eq!(db.up().unwrap(), 0, "no steps — genesis only");
    db.check_frontier().unwrap();
    assert_eq!(db.up().unwrap(), 0, "idempotent");

    // Genesis created both roots from the declared schemas.
    for table in ["widgets", "gadgets"] {
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "{table} exists");
    }
    let frontier = Migrator::<FreshDb>::new(&mut conn)
        .unwrap()
        .frontier()
        .unwrap();
    assert_eq!(frontier.get("widgets").map(String::as_str), Some("Widget"));
    assert_eq!(frontier.get("gadgets").map(String::as_str), Some("Gadget"));

    // Life happens between genesis and the first migration.
    conn.execute("INSERT INTO widgets (id, label) VALUES (1, 'flux')", [])
        .unwrap();

    // The first migration arrives later: same database, grown declaration.
    let mut db = Migrator::<GrownDb>::new(&mut conn).unwrap();
    assert_eq!(db.up().unwrap(), 1);
    db.check_frontier().unwrap();
    let (label, stars): (String, i64) = conn
        .query_row("SELECT label, stars FROM widgets WHERE id = 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((label.as_str(), stars), ("flux", 0));
}
