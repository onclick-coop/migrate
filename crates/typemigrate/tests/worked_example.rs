//! The worked example from PLAN.md, with hand-written trait impls (exactly
//! what `#[derive(Table)]` / `#[migration]` will generate — these impls are
//! the macros' expected expansion):
//!
//! ```text
//! UserV1 -> UserV2 (add full_name) -> { UserV3, Address } (split, fan-out)
//!             ^                            |
//!             +--- down: Grouped join -----+
//! ```

use typemigrate::{
    Column, ColumnDef, Eq, FetchRows, FromRow, Grouped, IntoRows, JoinSpec, Migrate, MigrateDown,
    MigrateError, MigrationGraph, Schema, Source, SqlKind, StepContext, Table, TableRef, ToRow,
    fetch_single_source_chunk, migrations, open_single_source, postgres, table_ref,
};

/// Row codecs — what `#[derive(Table)]` emits, hand-written here. One macro
/// keeps the four structs' impls honest without a proc macro.
macro_rules! row_codecs {
    ($ty:ident { $($field:ident),+ $(,)? }) => {
        impl FromRow for $ty {
            fn from_row(row: &postgres::Row) -> Result<Self, MigrateError> {
                Ok(Self { $($field: row.try_get(stringify!($field))?),+ })
            }
        }
        impl ToRow for $ty {
            fn values(&self) -> Vec<&(dyn postgres::types::ToSql + Sync)> {
                vec![$(&self.$field),+]
            }
        }
        impl FetchRows for $ty {
            fn open(cx: &mut StepContext<'_, '_>, cursor: &str) -> Result<(), MigrateError> {
                open_single_source::<$ty>(cx, cursor)
            }
            fn fetch_chunk(
                cx: &mut StepContext<'_, '_>,
                cursor: &str,
            ) -> Result<Vec<Self>, MigrateError> {
                fetch_single_source_chunk::<$ty>(cx, cursor)
            }
        }
    };
}

row_codecs!(UserV1 { id, first_name, last_name, address });
row_codecs!(UserV2 { id, full_name, address });
row_codecs!(UserV3 { id, full_name });
row_codecs!(Address { id, user_id, line });

// ---------------------------------------------------------------------------
// Version structs (nodes)

#[derive(Debug)]
struct UserV1 {
    id: i64,
    first_name: String,
    last_name: String,
    address: String,
}

#[derive(Debug)]
struct UserV2 {
    id: i64,
    full_name: String,
    address: Option<String>,
}

#[derive(Debug)]
struct UserV3 {
    id: i64,
    full_name: String,
}

#[derive(Debug)]
struct Address {
    #[allow(dead_code)] // written to the DB, never read back in this example
    id: i64,
    user_id: i64,
    line: String,
}

impl Table for UserV1 {
    const NAME: &'static str = "users";
    const VERSION_ID: &'static str = "UserV1";
    fn schema() -> Schema {
        Schema {
            table: "users",
            columns: vec![
                ColumnDef { name: "id", kind: SqlKind::BigInt, nullable: false, primary_key: true },
                ColumnDef { name: "first_name", kind: SqlKind::Text, nullable: false, primary_key: false },
                ColumnDef { name: "last_name", kind: SqlKind::Text, nullable: false, primary_key: false },
                ColumnDef { name: "address", kind: SqlKind::Text, nullable: false, primary_key: false },
            ],
        }
    }
}
impl Source for UserV1 {
    fn tables() -> Vec<TableRef> {
        vec![table_ref::<UserV1>()]
    }
    fn schemas() -> Vec<fn() -> Schema> {
        vec![UserV1::schema]
    }
}

impl Table for UserV2 {
    const NAME: &'static str = "users";
    const VERSION_ID: &'static str = "UserV2";
    fn schema() -> Schema {
        Schema {
            table: "users",
            columns: vec![
                ColumnDef { name: "id", kind: SqlKind::BigInt, nullable: false, primary_key: true },
                ColumnDef { name: "full_name", kind: SqlKind::Text, nullable: false, primary_key: false },
                ColumnDef { name: "address", kind: SqlKind::Text, nullable: true, primary_key: false },
            ],
        }
    }
}
impl Source for UserV2 {
    fn tables() -> Vec<TableRef> {
        vec![table_ref::<UserV2>()]
    }
    fn schemas() -> Vec<fn() -> Schema> {
        vec![UserV2::schema]
    }
}

impl Table for UserV3 {
    const NAME: &'static str = "users";
    const VERSION_ID: &'static str = "UserV3";
    fn schema() -> Schema {
        Schema {
            table: "users",
            columns: vec![
                ColumnDef { name: "id", kind: SqlKind::BigInt, nullable: false, primary_key: true },
                ColumnDef { name: "full_name", kind: SqlKind::Text, nullable: false, primary_key: false },
            ],
        }
    }
}
impl Source for UserV3 {
    fn tables() -> Vec<TableRef> {
        vec![table_ref::<UserV3>()]
    }
    fn schemas() -> Vec<fn() -> Schema> {
        vec![UserV3::schema]
    }
}

impl Table for Address {
    const NAME: &'static str = "addresses";
    const VERSION_ID: &'static str = "Address";
    fn schema() -> Schema {
        Schema {
            table: "addresses",
            columns: vec![
                ColumnDef { name: "id", kind: SqlKind::BigInt, nullable: false, primary_key: true },
                ColumnDef { name: "user_id", kind: SqlKind::BigInt, nullable: false, primary_key: false },
                ColumnDef { name: "line", kind: SqlKind::Text, nullable: false, primary_key: false },
            ],
        }
    }
}
impl Source for Address {
    fn tables() -> Vec<TableRef> {
        vec![table_ref::<Address>()]
    }
    fn schemas() -> Vec<fn() -> Schema> {
        vec![Address::schema]
    }
}

// Column markers for the down join (what the derive emits per struct).
mod user_v3 {
    use super::*;
    #[allow(non_camel_case_types)]
    pub(super) struct id;
    impl Column for id {
        type Table = UserV3;
        type SqlType = i64;
        const NAME: &'static str = "id";
    }
}
mod address {
    use super::*;
    #[allow(non_camel_case_types)]
    pub(super) struct user_id;
    impl Column for user_id {
        type Table = Address;
        type SqlType = i64;
        const NAME: &'static str = "user_id";
    }
}

// ---------------------------------------------------------------------------
// Migrations (edges)

/// UserV1 -> UserV2: map (exactly one row out).
impl Migrate for UserV2 {
    type From = UserV1;
    type On = ();
    fn migrate(row: UserV1) -> impl IntoRows<Self> {
        UserV2 {
            id: row.id,
            full_name: format!("{} {}", row.first_name, row.last_name),
            address: Some(row.address),
        }
    }
}

/// UserV2 -> UserV3: drop the address column.
impl Migrate for UserV3 {
    type From = UserV2;
    type On = ();
    fn migrate(row: UserV2) -> impl IntoRows<Self> {
        UserV3 { id: row.id, full_name: row.full_name }
    }
}

/// UserV2 -> Address: fan-out (one address row per non-empty line). Runs per
/// source row, so the Vec only ever holds one row's fan-out.
impl Migrate for Address {
    type From = UserV2;
    type On = ();
    fn migrate(row: UserV2) -> impl IntoRows<Self> {
        row.address
            .iter()
            .flat_map(|a| a.lines())
            .filter(|line| !line.trim().is_empty())
            .enumerate()
            .map(|(idx, line)| Address {
                // PK generation for fan-out rows is the one still-open v1
                // decision (PLAN.md); deterministic placeholder for now.
                id: row.id * 10 + idx as i64,
                user_id: row.id,
                line: line.to_string(),
            })
            .collect::<Vec<_>>()
    }
}

/// Down for the split step: reconstruct UserV2 from a total group join. The
/// match is forced to be exhaustive — the orphan arm is where the developer
/// decides loss (here: assert the invariant instead, aborting the step).
impl MigrateDown for UserV2 {
    type From = Grouped<UserV3, Address>;
    type On = Eq<user_v3::id, address::user_id>;
    fn migrate_down(group: Grouped<UserV3, Address>) -> impl IntoRows<Self> {
        match group {
            Grouped::Matched(user, addresses) => {
                let address = (!addresses.is_empty()).then(|| {
                    addresses.iter().map(|a| a.line.as_str()).collect::<Vec<_>>().join("\n")
                });
                Ok(Some(UserV2 { id: user.id, full_name: user.full_name, address }))
            }
            Grouped::Orphans(addresses) => Err(MigrateError::new(format!(
                "{} address rows reference no user",
                addresses.len()
            ))),
        }
    }
}

// ---------------------------------------------------------------------------
// The migrate bodies are pure functions: unit-testable without a database.

#[test]
fn v1_to_v2_concatenates_names() {
    let out = UserV2::migrate(UserV1 {
        id: 7,
        first_name: "Ada".into(),
        last_name: "Lovelace".into(),
        address: "12 Analytical Row".into(),
    })
    .into_rows()
    .unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].full_name, "Ada Lovelace");
    assert_eq!(out[0].address.as_deref(), Some("12 Analytical Row"));
}

#[test]
fn v2_to_address_fans_out_per_line() {
    let out = Address::migrate(UserV2 {
        id: 7,
        full_name: "Ada Lovelace".into(),
        address: Some("12 Analytical Row\nLondon".into()),
    })
    .into_rows()
    .unwrap();
    assert_eq!(out.len(), 2);
    assert!(out.iter().all(|a| a.user_id == 7));
}

#[test]
fn v2_to_address_filters_missing_addresses() {
    let out = Address::migrate(UserV2 { id: 7, full_name: "Ada".into(), address: None })
        .into_rows()
        .unwrap();
    assert!(out.is_empty());
}

#[test]
fn down_rejoins_users_and_addresses() {
    let out = UserV2::migrate_down(Grouped::Matched(
        UserV3 { id: 7, full_name: "Ada Lovelace".into() },
        vec![
            Address { id: 70, user_id: 7, line: "12 Analytical Row".into() },
            Address { id: 71, user_id: 7, line: "London".into() },
        ],
    ))
    .into_rows()
    .unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].address.as_deref(), Some("12 Analytical Row\nLondon"));
}

#[test]
fn down_orphans_abort_the_step() {
    let err = UserV2::migrate_down(Grouped::Orphans(vec![Address {
        id: 99,
        user_id: 404,
        line: "nowhere".into(),
    }]))
    .into_rows()
    .unwrap_err();
    assert!(err.message().contains("no user"));
}

// ---------------------------------------------------------------------------
// Registration and the graph

#[test]
fn registration_yields_flat_typed_edges() {
    let edges = migrations! {
        up: [UserV2, UserV3, Address],
        down: [UserV2],
    };
    assert_eq!(edges.len(), 4);

    // Forward edges: single source each.
    assert_eq!(edges[0].from, vec![table_ref::<UserV1>()]);
    assert_eq!(edges[0].to, table_ref::<UserV2>());
    assert_eq!(edges[2].to, table_ref::<Address>());
    assert!(edges[..3].iter().all(|e| e.color == typemigrate::EdgeColor::Forward));

    // The Grouped down registers one edge with two in-tables.
    let down = &edges[3];
    assert_eq!(down.color, typemigrate::EdgeColor::Reverse);
    assert_eq!(down.from, vec![table_ref::<UserV3>(), table_ref::<Address>()]);
    assert_eq!(down.to, table_ref::<UserV2>());
}

#[test]
fn join_declaration_is_reflected_at_runtime() {
    type On = <UserV2 as MigrateDown>::On;
    type From = <UserV2 as MigrateDown>::From;
    assert_eq!(<On as JoinSpec<From>>::columns(), Some(("id", "user_id")));
}

#[test]
fn graph_builds_from_registered_edges() {
    let graph = MigrationGraph::new(migrations! {
        up: [UserV2, UserV3, Address],
        down: [UserV2],
    })
    .expect("worked example graph must validate");
    assert_eq!(graph.edges().len(), 4);
}

/// End-to-end against a real Postgres. Skipped unless TYPEMIGRATE_TEST_DB is
/// set (e.g. postgres://postgres:typemigrate@localhost:5433/postgres).
/// Simulates *adoption*: the users table already exists at V1 with data, the
/// frontier says so, and `up` carries it through both steps.
#[test]
fn end_to_end_against_postgres() {
    let Ok(url) = std::env::var("TYPEMIGRATE_TEST_DB") else {
        eprintln!("skipping end_to_end_against_postgres: TYPEMIGRATE_TEST_DB not set");
        return;
    };
    let mut client = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    client
        .batch_execute(
            "DROP SCHEMA IF EXISTS tm_e2e CASCADE; CREATE SCHEMA tm_e2e; \
             SET search_path TO tm_e2e;",
        )
        .unwrap();

    // A pre-typemigrate database: V1 schema, live data.
    client.execute(&UserV1::schema().create_sql(None), &[]).unwrap();
    client
        .execute(
            "INSERT INTO users (id, first_name, last_name, address) VALUES \
             (1, 'Ada', 'Lovelace', '12 Analytical Row\nLondon'), \
             (2, 'Grace', 'Hopper', '1 Compiler Way'), \
             (3, 'Alan', 'Turing', '')",
            &[],
        )
        .unwrap();

    // Adopt: declare the current frontier by hand.
    {
        let mut runner = typemigrate::Runner::new(&mut client);
        runner.ensure_ledger().unwrap();
    }
    client
        .execute("INSERT INTO _typemigrate_frontier (table_name, version) VALUES ('users', 'UserV1')", &[])
        .unwrap();

    let graph = MigrationGraph::new(migrations! {
        up: [UserV2, UserV3, Address],
        down: [UserV2],
    })
    .unwrap();

    let applied = typemigrate::Runner::new(&mut client).up(&graph).unwrap();
    assert_eq!(applied, 2, "both steps pending from UserV1");

    // users is now V3: full_name derived, address column gone.
    let stmt = client.prepare("SELECT * FROM users").unwrap();
    let columns: Vec<&str> = stmt.columns().iter().map(|c| c.name()).collect();
    assert_eq!(columns, vec!["id", "full_name"]);
    let users = client.query("SELECT id, full_name FROM users ORDER BY id", &[]).unwrap();
    let names: Vec<String> = users.iter().map(|r| r.get("full_name")).collect();
    assert_eq!(names, vec!["Ada Lovelace", "Grace Hopper", "Alan Turing"]);

    // addresses fanned out one row per non-empty line.
    let addresses = client
        .query("SELECT user_id, line FROM addresses ORDER BY id", &[])
        .unwrap();
    let lines: Vec<(i64, String)> =
        addresses.iter().map(|r| (r.get("user_id"), r.get("line"))).collect();
    assert_eq!(
        lines,
        vec![
            (1, "12 Analytical Row".to_string()),
            (1, "London".to_string()),
            (2, "1 Compiler Way".to_string()),
        ]
    );

    // Ledger: frontier moved, log appended.
    let frontier = client
        .query("SELECT table_name, version FROM _typemigrate_frontier ORDER BY table_name", &[])
        .unwrap();
    let frontier: Vec<(String, String)> =
        frontier.iter().map(|r| (r.get("table_name"), r.get("version"))).collect();
    assert_eq!(
        frontier,
        vec![
            ("addresses".to_string(), "Address".to_string()),
            ("users".to_string(), "UserV3".to_string()),
        ]
    );
    let log = client
        .query("SELECT direction, status FROM _typemigrate_log ORDER BY seq", &[])
        .unwrap();
    assert_eq!(log.len(), 2);
    assert!(log.iter().all(|r| {
        r.get::<_, String>("direction") == "up" && r.get::<_, String>("status") == "applied"
    }));

    // Idempotent: nothing pending on a second run.
    let applied = typemigrate::Runner::new(&mut client).up(&graph).unwrap();
    assert_eq!(applied, 0);
}

#[test]
fn graph_derives_steps_for_the_worked_example() {
    let graph = MigrationGraph::new(migrations! {
        up: [UserV2, UserV3, Address],
        down: [UserV2],
    })
    .unwrap();

    // UserV1 is the genesis root: created empty at the start of history.
    assert_eq!(graph.roots().to_vec(), vec![table_ref::<UserV1>()]);

    let steps = graph.steps();
    assert_eq!(steps.len(), 2);

    // Step 1: UserV1 -> UserV2. "users" already exists (root); no down.
    assert_eq!(steps[0].sources, vec![table_ref::<UserV1>()]);
    assert!(steps[0].creates.is_empty());
    assert!(steps[0].drops.is_empty());
    assert!(!steps[0].reversible);

    // Step 2: the split. Creates "addresses", drops nothing, fully covered
    // by the Grouped down.
    assert_eq!(steps[1].sources, vec![table_ref::<UserV2>()]);
    assert_eq!(steps[1].edges.len(), 2);
    assert_eq!(steps[1].creates, vec!["addresses"]);
    assert!(steps[1].drops.is_empty());
    assert!(steps[1].reversible);
    assert_eq!(steps[1].reverse_edges.len(), 1);
}
