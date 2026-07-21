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
    Column, ColumnDef, Entity, Eq, FromRow, Grouped, GroupedFk, Id, IntoRows, JoinSpec, Migrate,
    MigrateDown, MigrateError, MigrationGraph, Produced, Root, Schema, Source, SqlKind, Table,
    TableRef, ToRow, migrations, postgres, table_ref,
};

// Version-independent entities: ids are typed by these, not by version
// structs (a user's identity outlives UserV1..V4).
struct Users;
impl Entity for Users {
    type Raw = i64;
}
struct Addresses;
impl Entity for Addresses {
    type Raw = i64;
}

/// Row codecs — what `#[derive(Table)]` emits, hand-written here. One macro
/// keeps the structs' impls honest without a proc macro.
macro_rules! row_codecs {
    ($ty:ident { $($field:ident: $fty:ty),+ $(,)? }) => {
        impl<B: typemigrate::Backend> FromRow<B> for $ty
        where
            $($fty: typemigrate::FromColumn<B>,)+
        {
            fn from_row(row: &B::Row<'_>) -> Result<Self, MigrateError> {
                Ok(Self {
                    $($field: typemigrate::FromColumn::<B>::from_column(
                        row,
                        stringify!($field),
                    )?),+
                })
            }
        }
        impl<B: typemigrate::Backend> ToRow<B> for $ty
        where
            $($fty: typemigrate::ToColumn<B>,)+
        {
            fn bind_row<'s>(&'s self, writer: &mut B::RowWriter<'s>) -> Result<(), MigrateError> {
                $(typemigrate::ToColumn::<B>::to_column(&self.$field, writer)?;)+
                Ok(())
            }
        }
    };
}

row_codecs!(UserV1 {
    id: Id<Users>,
    first_name: String,
    last_name: String,
    address: String,
});
row_codecs!(UserV2 {
    id: Id<Users>,
    full_name: String,
    address: Option<String>,
});
row_codecs!(UserV3 { id: Id<Users>, full_name: String });
row_codecs!(Address { id: Id<Addresses>, user_id: Id<Users>, line: String });
row_codecs!(UserV4 {
    id: Id<Users>,
    full_name: String,
    address_count: i64,
});

// ---------------------------------------------------------------------------
// Version structs (nodes)

#[derive(Debug)]
struct UserV1 {
    id: Id<Users>,
    first_name: String,
    last_name: String,
    address: String,
}

#[derive(Debug)]
struct UserV2 {
    id: Id<Users>,
    full_name: String,
    address: Option<String>,
}

#[derive(Debug)]
struct UserV3 {
    id: Id<Users>,
    full_name: String,
}

#[derive(Debug)]
struct Address {
    #[allow(dead_code)] // written to the DB, never read back in this example
    id: Id<Addresses>,
    user_id: Id<Users>,
    line: String,
}

impl Table for UserV1 {
    type Origin = Root;
    const GENERATION: u32 = 1;
    const NAME: &'static str = "users";
    const VERSION_ID: &'static str = "UserV1";
    fn schema() -> Schema {
        Schema {
            table: "users",
            columns: vec![
                ColumnDef {
                    name: "id",
                    kind: SqlKind::BigInt,
                    nullable: false,
                    primary_key: true,
                    default: None,
                    unique: false,
                    references: None,
                },
                ColumnDef {
                    name: "first_name",
                    kind: SqlKind::Text,
                    nullable: false,
                    primary_key: false,
                    default: None,
                    unique: false,
                    references: None,
                },
                ColumnDef {
                    name: "last_name",
                    kind: SqlKind::Text,
                    nullable: false,
                    primary_key: false,
                    default: None,
                    unique: false,
                    references: None,
                },
                ColumnDef {
                    name: "address",
                    kind: SqlKind::Text,
                    nullable: false,
                    primary_key: false,
                    default: None,
                    unique: false,
                    references: None,
                },
            ],
            indexes: &[],
        }
    }
}
impl Source for UserV1 {
    const MIN_GENERATION: u32 = UserV1::GENERATION;
    const MAX_GENERATION: u32 = UserV1::GENERATION;
    const TABLES: &'static [TableRef] = &[table_ref::<UserV1>()];
    fn schemas() -> Vec<fn() -> Schema> {
        vec![UserV1::schema]
    }
}

impl Table for UserV2 {
    type Origin = Produced;
    const GENERATION: u32 = 2;
    const NAME: &'static str = "users";
    const VERSION_ID: &'static str = "UserV2";
    fn schema() -> Schema {
        Schema {
            table: "users",
            columns: vec![
                ColumnDef {
                    name: "id",
                    kind: SqlKind::BigInt,
                    nullable: false,
                    primary_key: true,
                    default: None,
                    unique: false,
                    references: None,
                },
                ColumnDef {
                    name: "full_name",
                    kind: SqlKind::Text,
                    nullable: false,
                    primary_key: false,
                    default: None,
                    unique: false,
                    references: None,
                },
                ColumnDef {
                    name: "address",
                    kind: SqlKind::Text,
                    nullable: true,
                    primary_key: false,
                    default: None,
                    unique: false,
                    references: None,
                },
            ],
            indexes: &[],
        }
    }
}
impl Source for UserV2 {
    const MIN_GENERATION: u32 = UserV2::GENERATION;
    const MAX_GENERATION: u32 = UserV2::GENERATION;
    const TABLES: &'static [TableRef] = &[table_ref::<UserV2>()];
    fn schemas() -> Vec<fn() -> Schema> {
        vec![UserV2::schema]
    }
}

impl Table for UserV3 {
    type Origin = Produced;
    const GENERATION: u32 = 3;
    const NAME: &'static str = "users";
    const VERSION_ID: &'static str = "UserV3";
    fn schema() -> Schema {
        Schema {
            table: "users",
            columns: vec![
                ColumnDef {
                    name: "id",
                    kind: SqlKind::BigInt,
                    nullable: false,
                    primary_key: true,
                    default: None,
                    unique: false,
                    references: None,
                },
                ColumnDef {
                    name: "full_name",
                    kind: SqlKind::Text,
                    nullable: false,
                    primary_key: false,
                    default: None,
                    unique: false,
                    references: None,
                },
            ],
            indexes: &[],
        }
    }
}
impl Source for UserV3 {
    const MIN_GENERATION: u32 = UserV3::GENERATION;
    const MAX_GENERATION: u32 = UserV3::GENERATION;
    const TABLES: &'static [TableRef] = &[table_ref::<UserV3>()];
    fn schemas() -> Vec<fn() -> Schema> {
        vec![UserV3::schema]
    }
}

impl Table for Address {
    type Origin = Produced;
    const GENERATION: u32 = 3;
    const NAME: &'static str = "addresses";
    const VERSION_ID: &'static str = "Address";
    fn schema() -> Schema {
        Schema {
            table: "addresses",
            columns: vec![
                ColumnDef {
                    name: "id",
                    kind: SqlKind::BigInt,
                    nullable: false,
                    primary_key: true,
                    default: None,
                    unique: false,
                    references: None,
                },
                ColumnDef {
                    name: "user_id",
                    kind: SqlKind::BigInt,
                    nullable: false,
                    primary_key: false,
                    default: None,
                    unique: false,
                    // FK into users(id): what #[references(UserV3)] emits.
                    references: Some(("users", "id")),
                },
                ColumnDef {
                    name: "line",
                    kind: SqlKind::Text,
                    nullable: false,
                    primary_key: false,
                    default: None,
                    unique: false,
                    references: None,
                },
            ],
            indexes: &[],
        }
    }
}
impl Source for Address {
    const MIN_GENERATION: u32 = Address::GENERATION;
    const MAX_GENERATION: u32 = Address::GENERATION;
    const TABLES: &'static [TableRef] = &[table_ref::<Address>()];
    fn schemas() -> Vec<fn() -> Schema> {
        vec![Address::schema]
    }
}

/// The fan-in continuation: `{UserV3, Address} -> UserV4` folds the address
/// count back into users (and drops the addresses table). Registered only by
/// the second graph in the end-to-end test — registration is explicit, so
/// unregistered impls don't disturb the other tests' graphs.
#[derive(Debug)]
struct UserV4 {
    id: Id<Users>,
    full_name: String,
    address_count: i64,
}

impl Table for UserV4 {
    type Origin = Produced;
    const GENERATION: u32 = 4;
    const NAME: &'static str = "users";
    const VERSION_ID: &'static str = "UserV4";
    fn schema() -> Schema {
        Schema {
            table: "users",
            columns: vec![
                ColumnDef {
                    name: "id",
                    kind: SqlKind::BigInt,
                    nullable: false,
                    primary_key: true,
                    default: None,
                    unique: false,
                    references: None,
                },
                ColumnDef {
                    name: "full_name",
                    kind: SqlKind::Text,
                    nullable: false,
                    primary_key: false,
                    default: None,
                    unique: false,
                    references: None,
                },
                ColumnDef {
                    name: "address_count",
                    kind: SqlKind::BigInt,
                    nullable: false,
                    primary_key: false,
                    default: None,
                    unique: false,
                    references: None,
                },
            ],
            indexes: &[],
        }
    }
}
impl Source for UserV4 {
    const MIN_GENERATION: u32 = UserV4::GENERATION;
    const MAX_GENERATION: u32 = UserV4::GENERATION;
    const TABLES: &'static [TableRef] = &[table_ref::<UserV4>()];
    fn schemas() -> Vec<fn() -> Schema> {
        vec![UserV4::schema]
    }
}

// Column markers for the down join (what the derive emits per struct):
// Column identity, the single-column ColumnSet, and the per-backend-generic
// KeyDecode.
macro_rules! marker {
    ($table:ty, $name:ident, $sql:ty) => {
        #[allow(non_camel_case_types)]
        pub(super) struct $name;
        impl Column for $name {
            type Table = $table;
            type SqlType = $sql;
            const NAME: &'static str = stringify!($name);
        }
        impl typemigrate::ColumnSet for $name {
            type Table = $table;
            type SqlType = $sql;
            const COLUMNS: &'static [&'static str] = &[stringify!($name)];
        }
        impl<B: typemigrate::Backend> typemigrate::KeyDecode<B> for $name
        where
            $sql: typemigrate::FromColumn<B>,
        {
            fn decode_key(row: &B::Row<'_>) -> Result<$sql, MigrateError> {
                <$sql as typemigrate::FromColumn<B>>::from_column(row, stringify!($name))
            }
        }
    };
}
mod user_v3 {
    use super::*;
    marker!(UserV3, id, Id<Users>);
    // #[key] field: the PK constraint is the compile-time uniqueness
    // evidence required of a join's driver column.
    impl typemigrate::Unique for id {}
}
mod address {
    use super::*;
    marker!(Address, user_id, Id<Users>);
    // What #[references(UserV3)] emits: the FK evidence GroupedFk consumes.
    impl typemigrate::References<UserV3> for user_id {}
}

// GroupedFk's driver bound is Keyed<Key = L> (the FK references THE key),
// so the hand impls include what the derive would emit for #[key].
impl typemigrate::Keyed for UserV3 {
    type Key = user_v3::id;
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
        UserV3 {
            id: row.id,
            full_name: row.full_name,
        }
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
                // Ids are ordinary fields: the migration supplies them, and
                // the scheme is the developer's choice (here: a simple
                // deterministic one adequate for this example).
                id: Id(row.id.0 * 10 + idx as i64),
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
                    addresses
                        .iter()
                        .map(|a| a.line.as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                });
                Ok(Some(UserV2 {
                    id: user.id,
                    full_name: user.full_name,
                    address,
                }))
            }
            Grouped::Orphans(addresses) => Err(MigrateError::new(format!(
                "{} address rows reference no user",
                addresses.len()
            ))),
        }
    }
}

/// Fan-in via the FK-backed join: `user_id` carries `References<UserV3>`
/// evidence (the FOREIGN KEY the database enforces), so orphans are
/// statically impossible — no match, no orphan arm to write. Compare the
/// down migration below, which uses plain `Grouped` and must decide.
impl Migrate for UserV4 {
    type From = GroupedFk<UserV3, Address>;
    type On = Eq<user_v3::id, address::user_id>;
    fn migrate(GroupedFk(user, addresses): GroupedFk<UserV3, Address>) -> impl IntoRows<Self> {
        UserV4 {
            id: user.id,
            full_name: user.full_name,
            address_count: addresses.len() as i64,
        }
    }
}

// The frontier tie at const time: with the manifest's forward list, the
// declared heads are checked during cargo check — before any test runs.
typemigrate::const_frontier! {
    up: [UserV2, UserV3, Address],
    frontier: [UserV3, Address],
}

// The FULL graph validation at const time: every rule the runtime validator
// enforces (generations, producers, step grouping/cycles, name ambiguity,
// reverse mirrors/coverage), plus the frontier — during cargo check.
typemigrate::const_migrations! {
    up: [UserV2, UserV3, Address],
    down: [UserV2],
    frontier: [UserV3, Address],
}

// The bigger graph including the fan-in (no frontier section: UserV4 is the
// head there, and the e2e's graphs differ from the primary declaration).
typemigrate::const_migrations! {
    up: [UserV2, UserV3, Address, UserV4],
    down: [UserV2],
}

// Gateway aliases resolve through the macro too: declaring the frontier in
// the app's own vocabulary means the const assertion and the app's types
// cannot drift apart — the full app-schemas-match-migrated-state invariant,
// checked at cargo check.
use self::Address as CurrentAddress;
use self::UserV3 as CurrentUser;
typemigrate::const_frontier! {
    up: [UserV2, UserV3, Address],
    frontier: [CurrentUser, CurrentAddress],
}

// ---------------------------------------------------------------------------
// The migrate bodies are pure functions: unit-testable without a database.

#[test]
fn v1_to_v2_concatenates_names() {
    let out = UserV2::migrate(UserV1 {
        id: Id(7),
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
        id: Id(7),
        full_name: "Ada Lovelace".into(),
        address: Some("12 Analytical Row\nLondon".into()),
    })
    .into_rows()
    .unwrap();
    assert_eq!(out.len(), 2);
    assert!(out.iter().all(|a| a.user_id == Id(7)));
}

#[test]
fn v2_to_address_filters_missing_addresses() {
    let out = Address::migrate(UserV2 {
        id: Id(7),
        full_name: "Ada".into(),
        address: None,
    })
    .into_rows()
    .unwrap();
    assert!(out.is_empty());
}

#[test]
fn down_rejoins_users_and_addresses() {
    let out = UserV2::migrate_down(Grouped::Matched(
        UserV3 {
            id: Id(7),
            full_name: "Ada Lovelace".into(),
        },
        vec![
            Address {
                id: Id(70),
                user_id: Id(7),
                line: "12 Analytical Row".into(),
            },
            Address {
                id: Id(71),
                user_id: Id(7),
                line: "London".into(),
            },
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
        id: Id(99),
        user_id: Id(404),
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
    assert!(
        edges[..3]
            .iter()
            .all(|e| e.color == typemigrate::EdgeColor::Forward)
    );

    // The Grouped down registers one edge with two in-tables.
    let down = &edges[3];
    assert_eq!(down.color, typemigrate::EdgeColor::Reverse);
    assert_eq!(
        down.from,
        vec![table_ref::<UserV3>(), table_ref::<Address>()]
    );
    assert_eq!(down.to, table_ref::<UserV2>());
}

#[test]
fn join_declaration_is_reflected_at_runtime() {
    type On = <UserV2 as MigrateDown>::On;
    type From = <UserV2 as MigrateDown>::From;
    assert_eq!(
        <On as JoinSpec<From>>::columns(),
        Some((&["id"][..], &["user_id"][..]))
    );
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

/// Connect to the test database (if configured) and reset an isolated schema
/// for one test. Returns None — skipping the test — when TYPEMIGRATE_TEST_DB
/// is unset (e.g. postgres://postgres:typemigrate@localhost:5433/postgres).
fn connect_and_reset(schema: &str) -> Option<postgres::Client> {
    let Ok(url) = std::env::var("TYPEMIGRATE_TEST_DB") else {
        eprintln!("skipping: TYPEMIGRATE_TEST_DB not set");
        return None;
    };
    let mut client = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    client
        .batch_execute(&format!(
            "DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}; \
             SET search_path TO {schema};"
        ))
        .unwrap();
    Some(client)
}

/// Simulate *adoption* of a pre-typemigrate database: the users table already
/// exists at V1 with data, and the frontier is declared by hand.
fn adopt_users_at_v1(client: &mut postgres::Client) {
    client
        .execute(&UserV1::schema().create_sql(None), &[])
        .unwrap();
    client
        .execute(
            "INSERT INTO users (id, first_name, last_name, address) VALUES \
             (1, 'Ada', 'Lovelace', '12 Analytical Row\nLondon'), \
             (2, 'Grace', 'Hopper', '1 Compiler Way'), \
             (3, 'Alan', 'Turing', '')",
            &[],
        )
        .unwrap();
    typemigrate::PgRunner::new(client).ensure_ledger().unwrap();
    client
        .execute(
            "INSERT INTO _typemigrate_frontier (table_name, version) VALUES ('users', 'UserV1')",
            &[],
        )
        .unwrap();
}

#[test]
fn end_to_end_against_postgres() {
    let Some(mut client) = connect_and_reset("tm_e2e") else {
        return;
    };
    adopt_users_at_v1(&mut client);

    let graph = MigrationGraph::new(migrations! {
        up: [UserV2, UserV3, Address],
        down: [UserV2],
    })
    .unwrap();

    let applied = typemigrate::PgRunner::new(&mut client).up(&graph).unwrap();
    assert_eq!(applied, 2, "both steps pending from UserV1");

    // users is now V3: full_name derived, address column gone.
    let stmt = client.prepare("SELECT * FROM users").unwrap();
    let columns: Vec<&str> = stmt.columns().iter().map(|c| c.name()).collect();
    assert_eq!(columns, vec!["id", "full_name"]);
    let users = client
        .query("SELECT id, full_name FROM users ORDER BY id", &[])
        .unwrap();
    let names: Vec<String> = users.iter().map(|r| r.get("full_name")).collect();
    assert_eq!(names, vec!["Ada Lovelace", "Grace Hopper", "Alan Turing"]);

    // addresses fanned out one row per non-empty line.
    let addresses = client
        .query("SELECT user_id, line FROM addresses ORDER BY id", &[])
        .unwrap();
    let lines: Vec<(i64, String)> = addresses
        .iter()
        .map(|r| (r.get("user_id"), r.get("line")))
        .collect();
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
        .query(
            "SELECT table_name, version FROM _typemigrate_frontier ORDER BY table_name",
            &[],
        )
        .unwrap();
    let frontier: Vec<(String, String)> = frontier
        .iter()
        .map(|r| (r.get("table_name"), r.get("version")))
        .collect();
    assert_eq!(
        frontier,
        vec![
            ("addresses".to_string(), "Address".to_string()),
            ("users".to_string(), "UserV3".to_string()),
        ]
    );
    let log = client
        .query(
            "SELECT direction, status FROM _typemigrate_log ORDER BY seq",
            &[],
        )
        .unwrap();
    assert_eq!(log.len(), 2);
    assert!(log.iter().all(|r| {
        r.get::<_, String>("direction") == "up" && r.get::<_, String>("status") == "applied"
    }));

    // Idempotent: nothing pending on a second run.
    let applied = typemigrate::PgRunner::new(&mut client).up(&graph).unwrap();
    assert_eq!(applied, 0);

    // ------------------------------------------------------------------
    // Phase 2: the fan-in — exercises the Grouped merge-join forward.
    // An orphan address (no matching user) and one group bigger than a
    // fetch chunk (2500 rows) stresses chunk-spanning. The FOREIGN KEY makes
    // orphan addresses impossible AT THE DATABASE — the insert that used to
    // exercise the orphan arm now cannot happen, which is why GroupedFk
    // needs no orphan arm at all.
    let orphan = client.execute(
        "INSERT INTO addresses (id, user_id, line) VALUES (99, 404, 'nowhere')",
        &[],
    );
    assert!(orphan.is_err(), "FK constraint rejects orphan rows");
    client
        .execute(
            "INSERT INTO addresses (id, user_id, line) \
             SELECT 1000 + g, 2, 'bulk ' || g FROM generate_series(1, 2500) g",
            &[],
        )
        .unwrap();

    let graph2 = MigrationGraph::new(migrations! {
        up: [UserV2, UserV3, Address, UserV4],
        down: [UserV2],
    })
    .unwrap();
    let applied = typemigrate::PgRunner::new(&mut client).up(&graph2).unwrap();
    assert_eq!(applied, 1, "only the fan-in step is pending");

    let users = client
        .query(
            "SELECT id, full_name, address_count FROM users ORDER BY id",
            &[],
        )
        .unwrap();
    let rows: Vec<(i64, String, i64)> = users
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect();
    assert_eq!(
        rows,
        vec![
            (1, "Ada Lovelace".to_string(), 2),
            (2, "Grace Hopper".to_string(), 2501),
            (3, "Alan Turing".to_string(), 0),
        ],
        "counts joined per user"
    );

    // addresses was folded in and dropped by the same swap txn.
    let gone: Option<String> = client
        .query_one("SELECT to_regclass('tm_e2e.addresses')::text", &[])
        .unwrap()
        .get(0);
    assert_eq!(gone, None, "addresses table dropped");

    let frontier = client
        .query(
            "SELECT table_name, version FROM _typemigrate_frontier ORDER BY table_name",
            &[],
        )
        .unwrap();
    let frontier: Vec<(String, String)> = frontier
        .iter()
        .map(|r| (r.get("table_name"), r.get("version")))
        .collect();
    assert_eq!(frontier, vec![("users".to_string(), "UserV4".to_string())]);

    let applied = typemigrate::PgRunner::new(&mut client).up(&graph2).unwrap();
    assert_eq!(applied, 0);
}

/// Opt-in throughput smoke (set TYPEMIGRATE_BULK=1 as well): 100k users
/// through both steps = 300k rows written (V2, V3, addresses). Prints the
/// wall time; run with `-- --nocapture`.
#[test]
fn bulk_throughput_against_postgres() {
    if std::env::var("TYPEMIGRATE_BULK").is_err() {
        eprintln!("skipping bulk_throughput_against_postgres: TYPEMIGRATE_BULK not set");
        return;
    }
    let Some(mut client) = connect_and_reset("tm_bulk") else {
        return;
    };
    client
        .execute(&UserV1::schema().create_sql(None), &[])
        .unwrap();
    client
        .execute(
            "INSERT INTO users (id, first_name, last_name, address) \
             SELECT g, 'First' || g, 'Last' || g, g || ' Some Street' \
             FROM generate_series(1, 100000) g",
            &[],
        )
        .unwrap();
    typemigrate::PgRunner::new(&mut client)
        .ensure_ledger()
        .unwrap();
    client
        .execute(
            "INSERT INTO _typemigrate_frontier (table_name, version) VALUES ('users', 'UserV1')",
            &[],
        )
        .unwrap();

    let graph = MigrationGraph::new(migrations! {
        up: [UserV2, UserV3, Address],
        down: [UserV2],
    })
    .unwrap();
    let start = std::time::Instant::now();
    assert_eq!(
        typemigrate::PgRunner::new(&mut client).up(&graph).unwrap(),
        2
    );
    eprintln!(
        "bulk up: 100k users -> V3 + addresses (300k rows written) in {:?}",
        start.elapsed()
    );

    let count: i64 = client
        .query_one("SELECT count(*) FROM addresses", &[])
        .unwrap()
        .get(0);
    assert_eq!(count, 100_000);
}

/// Code-hash drift: hashes flow into the log per step, and editing a
/// migration after it ran is warned about — never re-run. Manifest edges
/// carry no hashes by default, so this test stamps them by hand (standing in
/// for what #[migration] does at expansion time).
#[test]
fn code_hash_drift_against_postgres() {
    let Some(mut client) = connect_and_reset("tm_drift") else {
        return;
    };
    adopt_users_at_v1(&mut client);

    let mut edges = migrations! {
        up: [UserV2, UserV3, Address],
        down: [UserV2],
    };
    for edge in &mut edges {
        edge.code_hash = "cafebabecafebabe";
    }
    let graph = MigrationGraph::new(edges).unwrap();
    assert_eq!(
        typemigrate::PgRunner::new(&mut client).up(&graph).unwrap(),
        2
    );

    // One combined hash per step: the split step has two edges.
    let hashes: Vec<String> = client
        .query("SELECT code_hash FROM _typemigrate_log ORDER BY seq", &[])
        .unwrap()
        .iter()
        .map(|r| r.get("code_hash"))
        .collect();
    assert_eq!(
        hashes,
        vec!["cafebabecafebabe", "cafebabecafebabe+cafebabecafebabe"]
    );

    // In-sync graph: no drift.
    assert!(
        typemigrate::PgRunner::new(&mut client)
            .check_drift(&graph)
            .unwrap()
            .is_empty()
    );

    // Simulate an edited body: the logged hash no longer matches.
    client
        .execute(
            "UPDATE _typemigrate_log SET code_hash = 'stale' WHERE seq = 2",
            &[],
        )
        .unwrap();
    let warnings = typemigrate::PgRunner::new(&mut client)
        .check_drift(&graph)
        .unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("[UserV2]"), "{}", warnings[0]);
    assert!(warnings[0].contains("NOT be re-run"), "{}", warnings[0]);

    // Drift warns; it never re-applies: nothing is pending.
    assert_eq!(
        typemigrate::PgRunner::new(&mut client).up(&graph).unwrap(),
        0
    );
}

/// The sync loop: pin users back to V2 (the plan shows addresses dragged
/// along and the projected end state), verify the rejoin, then sync to heads
/// to re-apply — `up S, down S, up S` in the log with a stable step
/// identity. Plus the pin edge cases.
#[test]
fn down_and_reapply_against_postgres() {
    use typemigrate::{DownTo, PgRunner, Target};

    let Some(mut client) = connect_and_reset("tm_down") else {
        return;
    };
    adopt_users_at_v1(&mut client);

    let graph = MigrationGraph::new(migrations! {
        up: [UserV2, UserV3, Address],
        down: [UserV2],
    })
    .unwrap();
    assert_eq!(PgRunner::new(&mut client).up(&graph).unwrap(), 2);

    // Pin users at V2: the split unwinds BOTH users and addresses (one
    // atomic step) — the drag-along and the projected frontier (addresses
    // absent) are visible before execution.
    {
        let mut runner = PgRunner::new(&mut client);
        let plan = runner
            .plan_sync(&graph, &Target::heads().pin::<UserV2>())
            .unwrap();
        assert_eq!(plan.downs.len(), 1);
        assert!(plan.ups.is_empty());
        assert_eq!(plan.downs[0].reverts.len(), 2);
        assert_eq!(plan.downs[0].restores, vec![table_ref::<UserV2>()]);
        assert_eq!(
            plan.frontier,
            std::collections::HashMap::from([("users".to_string(), "UserV2".to_string())]),
            "projection shows addresses gone"
        );
        let report = runner.run_sync(&graph, &plan).unwrap();
        assert_eq!((report.reverted, report.applied), (1, 0));
    }

    // users is back at V2: address column rejoined from the fan-out rows.
    let stmt = client.prepare("SELECT * FROM users").unwrap();
    let columns: Vec<&str> = stmt.columns().iter().map(|c| c.name()).collect();
    assert_eq!(columns, vec!["id", "full_name", "address"]);
    let users = client
        .query("SELECT id, address FROM users ORDER BY id", &[])
        .unwrap();
    let addresses: Vec<Option<String>> = users.iter().map(|r| r.get("address")).collect();
    assert_eq!(
        addresses,
        vec![
            Some("12 Analytical Row\nLondon".to_string()),
            Some("1 Compiler Way".to_string()),
            // Alan's forward-migrated empty address filtered to zero rows;
            // the down's Matched(_, []) arm restores None — accepted loss,
            // written in the down impl.
            None,
        ]
    );
    let gone: Option<String> = client
        .query_one("SELECT to_regclass('tm_down.addresses')::text", &[])
        .unwrap()
        .get(0);
    assert_eq!(gone, None, "addresses dropped by the down");
    let frontier: Vec<(String, String)> = client
        .query(
            "SELECT table_name, version FROM _typemigrate_frontier ORDER BY table_name",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| (r.get("table_name"), r.get("version")))
        .collect();
    assert_eq!(frontier, vec![("users".to_string(), "UserV2".to_string())]);

    // History is append-only: up, up, down.
    let log: Vec<String> = client
        .query("SELECT direction FROM _typemigrate_log ORDER BY seq", &[])
        .unwrap()
        .iter()
        .map(|r| r.get("direction"))
        .collect();
    assert_eq!(log, vec!["up", "up", "down"]);

    // Re-apply by syncing to heads (no pins): same step, same identity
    // (code_hash is not identity), so the dev loop "pin back, fix the code,
    // sync to heads" leaves a clean linear history.
    {
        let mut runner = PgRunner::new(&mut client);
        let plan = runner.plan_sync(&graph, &Target::heads()).unwrap();
        assert!(plan.downs.is_empty());
        assert_eq!(plan.ups.len(), 1);
        assert_eq!(plan.ups[0].sources, vec![table_ref::<UserV2>()]);
        let report = runner.run_sync(&graph, &plan).unwrap();
        assert_eq!((report.reverted, report.applied), (0, 1));
    }
    assert_eq!(PgRunner::new(&mut client).up(&graph).unwrap(), 0);
    let count: i64 = client
        .query_one("SELECT count(*) FROM addresses", &[])
        .unwrap()
        .get(0);
    assert_eq!(count, 3);
    let step_ids: Vec<String> = client
        .query("SELECT step_id FROM _typemigrate_log ORDER BY seq", &[])
        .unwrap()
        .iter()
        .map(|r| r.get("step_id"))
        .collect();
    assert_eq!(step_ids.len(), 4);
    assert_eq!(step_ids[1], step_ids[2], "down mirrors the same step id");
    assert_eq!(
        step_ids[1], step_ids[3],
        "re-applied step keeps its identity"
    );

    // Pin edge cases.
    let mut runner = PgRunner::new(&mut client);
    // History-addressed revert survives: LastRun = the re-applied split.
    let plan = runner.plan_down(&graph, DownTo::LastRun).unwrap();
    assert_eq!(plan.entries.len(), 1);
    // Pinning at the current state is a no-op plan.
    let plan = runner
        .plan_sync(&graph, &Target::heads().pin::<UserV3>())
        .unwrap();
    assert!(plan.is_empty());
    // Pinning to V1 needs the V1->V2 step reverted, which has no down:
    // refused, named.
    let err = runner
        .plan_sync(&graph, &Target::heads().pin::<UserV1>())
        .unwrap_err();
    assert!(err.message().contains("UserV1"), "{err}");
    assert!(err.message().contains("reverse coverage"), "{err}");
    // Pinning one table twice is contradictory.
    let err = runner
        .plan_sync(&graph, &Target::heads().pin::<UserV2>().pin::<UserV3>())
        .unwrap_err();
    assert!(err.message().contains("pinned more than once"), "{err}");

    // The frontier config's tuple drives sync directly (its third hat):
    // exactly the current declared state is a no-op plan...
    let plan = runner
        .plan_sync(&graph, &Target::exactly::<(UserV3, Address)>())
        .unwrap();
    assert!(plan.is_empty());
    // ...an old commit's declared state is a rollback — complete even
    // though addresses goes unmentioned, because unwinding removes it.
    let plan = runner
        .plan_sync(&graph, &Target::exactly::<(UserV2,)>())
        .unwrap();
    assert_eq!(plan.downs.len(), 1);
    assert_eq!(
        plan.frontier,
        std::collections::HashMap::from([("users".to_string(), "UserV2".to_string())])
    );
    // ...and a declaration that misses a live table is caught, not silently
    // partial.
    let err = runner
        .plan_sync(&graph, &Target::exactly::<(UserV3,)>())
        .unwrap_err();
    assert!(err.message().contains("`addresses`"), "{err}");
    assert!(err.message().contains("does not include"), "{err}");
}

#[test]
fn declared_frontier_checks_against_graph_heads() {
    let graph = MigrationGraph::new(migrations! {
        up: [UserV2, UserV3, Address],
        down: [UserV2],
    })
    .unwrap();

    // heads = the frontier a full up-walk ends at.
    assert_eq!(
        graph.heads(),
        vec![table_ref::<Address>(), table_ref::<UserV3>()]
    );

    // The declaration matching the heads passes (tuple order is irrelevant).
    graph.check_frontier::<(UserV3, Address)>().unwrap();
    graph.check_frontier::<(Address, UserV3)>().unwrap();

    // Declaring a non-head version: caught, named.
    let err = graph.check_frontier::<(UserV2, Address)>().unwrap_err();
    assert!(
        err.to_string().contains("`users` is declared at `UserV2`"),
        "{err}"
    );
    assert!(err.to_string().contains("`UserV3`"), "{err}");

    // Forgetting a live table: caught, named.
    let err = graph.check_frontier::<(UserV3,)>().unwrap_err();
    assert!(err.to_string().contains("`addresses`"), "{err}");
    assert!(err.to_string().contains("not declared"), "{err}");

    // Declaring two versions of one table: caught.
    let err = graph
        .check_frontier::<(UserV3, Address, UserV1)>()
        .unwrap_err();
    assert!(err.to_string().contains("declared more than once"), "{err}");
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
