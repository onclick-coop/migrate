//! Indexes end to end (SQLite in-memory), through both declaration
//! surfaces:
//!
//! - `#[unique_index(org_id, email)]` — the atomic sugar: one token emits
//!   the DDL entry AND the `UniqueColumns` witness (which grants the marker
//!   tuple its `Unique` evidence — proven here by driving a merge-join with
//!   a unique-index tuple that is NOT the key).
//! - `#[indexes]` + a manual `TableIndexes` impl — the trait surface, with
//!   `IndexDef::unique`'s bound requiring the hand-written witness.
//!
//! Also pinned: declared indexes are created on rewrite (adopted tables
//! start with none — declaration is the source of truth), UNIQUE entries
//! are enforced by the database, and orphans/grouping behave per the
//! composite-key semantics.

use typemigrate::{
    Backend, Eq, Grouped, IndexDef, IntoRows, Migrate, MigrationGraph, MigrationList, Sqlite,
    SqliteRunner, Table, TableIndexes, UniqueColumns, Up, rusqlite,
};

#[derive(Table)]
#[table = "accounts"]
#[unique_index(org_id, email)]
struct AccountV1 {
    #[key]
    id: i64,
    org_id: i64,
    email: String,
}
impl typemigrate::Generation for AccountV1 {
    type After = typemigrate::Root;
}

#[derive(Table)]
#[table = "logins"]
struct Login {
    #[key]
    #[allow(dead_code)]
    id: i64,
    org_id: i64,
    email: String,
}
impl typemigrate::Generation for Login {
    type After = typemigrate::Root;
}

/// The manual trait surface: full declaration in a normal, type-checked
/// impl. `IndexDef::unique`'s bound will not compile without the
/// `UniqueColumns` witness below.
#[derive(Table)]
#[table = "accounts"]
#[indexes]
struct AccountV2 {
    #[key]
    id: i64,
    org_id: i64,
    email: String,
    login_count: i64,
}
impl typemigrate::Generation for AccountV2 {
    type After = AccountV1;
}

impl UniqueColumns<(account_v2::org_id, account_v2::email)> for AccountV2 {}

impl TableIndexes for AccountV2 {
    const INDEXES: &'static [IndexDef] = &[
        IndexDef::unique::<AccountV2, (account_v2::org_id, account_v2::email)>(),
        IndexDef::on::<AccountV2, account_v2::login_count>(),
    ];
}

/// The evidence test: the join driver is the UNIQUE-INDEX tuple, not the
/// key — `(org_id, email)` is `Unique` purely because `#[unique_index]`
/// emitted the witness.
impl Migrate for AccountV2 {
    type From = Grouped<AccountV1, Login>;
    type On = Eq<(account_v1::org_id, account_v1::email), (login::org_id, login::email)>;
    fn migrate(group: Grouped<AccountV1, Login>) -> impl IntoRows<Self> {
        match group {
            Grouped::Matched(account, logins) => vec![AccountV2 {
                id: account.id,
                org_id: account.org_id,
                email: account.email,
                login_count: logins.len() as i64,
            }],
            Grouped::Orphans(_) => vec![],
        }
    }
}

#[test]
fn both_surfaces_reach_schema() {
    assert_eq!(
        AccountV1::schema().indexes,
        &[IndexDef {
            columns: &["org_id", "email"],
            unique: true
        }]
    );
    assert_eq!(
        AccountV2::schema().indexes,
        &[
            IndexDef {
                columns: &["org_id", "email"],
                unique: true
            },
            IndexDef {
                columns: &["login_count"],
                unique: false
            }
        ]
    );
    // No declaration = the derive's empty default impl.
    assert_eq!(Login::schema().indexes, &[] as &[IndexDef]);
}

#[test]
fn indexes_created_on_rewrite_and_enforced() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    SqliteRunner::new(&mut conn).ensure_ledger().unwrap();
    // Adoption: hand-created, NO indexes — the first rewrite installs the
    // declared ones.
    for schema in [AccountV1::schema(), Login::schema()] {
        conn.execute_batch(&format!(
            "{};",
            <Sqlite as Backend>::create_table_sql(&schema, None, &[])
        ))
        .unwrap();
    }
    conn.execute_batch(
        "INSERT INTO _typemigrate_frontier (table_name, version) VALUES
             ('accounts', 'AccountV1'), ('logins', 'Login');
         INSERT INTO accounts (id, org_id, email) VALUES
             (1, 1, 'a@x'), (2, 1, 'b@x'), (3, 2, 'a@x');
         INSERT INTO logins (id, org_id, email) VALUES
             (1, 1, 'a@x'), (2, 1, 'a@x'), (3, 2, 'a@x'), (4, 9, 'ghost@x');",
    )
    .unwrap();

    let graph = MigrationGraph::new(<(Up<AccountV2>,)>::to_edges()).unwrap();
    assert_eq!(SqliteRunner::new(&mut conn).up(&graph).unwrap(), 1);

    // The composite tuple grouped correctly: same email, different orgs.
    let counts: Vec<(i64, i64)> = conn
        .prepare("SELECT id, login_count FROM accounts ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(counts, vec![(1, 2), (2, 0), (3, 1)]);

    // Declared indexes exist post-rewrite, with the UNIQUE keyword where
    // declared.
    let unique_sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'tm_accounts_org_id_email_idx'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        unique_sql.starts_with("CREATE UNIQUE INDEX"),
        "{unique_sql}"
    );
    let plain_sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'tm_accounts_login_count_idx'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(plain_sql.starts_with("CREATE INDEX"), "{plain_sql}");

    // The unique index is real: the database rejects a duplicate pair.
    let dup = conn.execute(
        "INSERT INTO accounts (id, org_id, email, login_count) VALUES (99, 1, 'a@x', 0)",
        [],
    );
    assert!(
        dup.is_err(),
        "UNIQUE index rejects duplicate (org_id, email)"
    );
    // ...while the same email in another org is fine.
    conn.execute(
        "INSERT INTO accounts (id, org_id, email, login_count) VALUES (99, 3, 'a@x', 0)",
        [],
    )
    .unwrap();
}
