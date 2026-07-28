//! Composite keys end to end (SQLite in-memory): a table keyed by
//! `(org_id, user_id)`, and a merge-join ON the marker tuple. The fixture
//! is chosen so a single-column join would be WRONG: `user_id` 10 exists in
//! two orgs, and only the composite key separates their groups. Row counts
//! exceed a fetch chunk, so the multi-column keyset resume
//! (`(k1, k2, rowid) > (...)`) is exercised, not just the first page.

use typemigrate::{
    Backend, Entity, Eq, Grouped, Id, IntoRows, JoinSpec, Migrate, MigrationGraph, MigrationList,
    Sqlite, SqliteRunner, Table, Up, rusqlite,
};

struct Orgs;
impl Entity for Orgs {
    type Raw = i64;
}

#[derive(Table)]
#[table = "members"]
struct MemberV1 {
    #[key]
    org_id: Id<Orgs>,
    #[key]
    user_id: i64,
    role: String,
}
impl typemigrate::Generation for MemberV1 {
    type After = typemigrate::Root;
}

#[derive(Table)]
#[table = "visits"]
struct Visit {
    #[key]
    #[allow(dead_code)]
    id: i64,
    org_id: Id<Orgs>,
    user_id: i64,
}
impl typemigrate::Generation for Visit {
    type After = typemigrate::Root;
}

#[derive(Table)]
#[table = "members"]
struct MemberV2 {
    #[key]
    org_id: Id<Orgs>,
    #[key]
    user_id: i64,
    role: String,
    visit_count: i64,
}
impl typemigrate::Generation for MemberV2 {
    type After = MemberV1;
}

/// Fan-in over the COMPOSITE key: the tuple of markers is the driver (it
/// carries the `Unique` evidence the derive emitted for the `#[key]` pair;
/// neither column has it alone).
impl Migrate for MemberV2 {
    type From = Grouped<MemberV1, Visit>;
    type On = Eq<(member_v1::org_id, member_v1::user_id), (visit::org_id, visit::user_id)>;
    fn migrate(group: Grouped<MemberV1, Visit>) -> impl IntoRows<Self> {
        match group {
            Grouped::Matched(member, visits) => vec![MemberV2 {
                org_id: member.org_id,
                user_id: member.user_id,
                role: member.role,
                visit_count: visits.len() as i64,
            }],
            // Orphan visits (no member) are dropped, explicitly.
            Grouped::Orphans(_) => vec![],
        }
    }
}

#[test]
fn composite_key_ddl_renders_table_level() {
    let pg = MemberV1::schema().create_sql(None);
    assert!(
        pg.contains(", PRIMARY KEY (\"org_id\", \"user_id\")"),
        "postgres DDL: {pg}"
    );
    assert!(!pg.contains("\"org_id\" BIGINT NOT NULL PRIMARY KEY"));
    let lite = <Sqlite as Backend>::create_table_sql(&MemberV1::schema(), None, &[]);
    assert!(
        lite.contains(", PRIMARY KEY (\"org_id\", \"user_id\")"),
        "sqlite DDL: {lite}"
    );
}

#[test]
fn composite_join_declaration_is_reflected() {
    type On = <MemberV2 as Migrate>::On;
    type From = <MemberV2 as Migrate>::From;
    assert_eq!(
        <On as JoinSpec<From>>::columns(),
        Some((&["org_id", "user_id"][..], &["org_id", "user_id"][..]))
    );
}

#[test]
fn composite_key_merge_join_end_to_end() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    SqliteRunner::new(&mut conn).ensure_ledger().unwrap();
    for schema in [MemberV1::schema(), Visit::schema()] {
        conn.execute_batch(&format!(
            "{};",
            <Sqlite as Backend>::create_table_sql(&schema, None, &[])
        ))
        .unwrap();
    }
    conn.execute_batch(
        "INSERT INTO _typemigrate_frontier (table_name, version) VALUES
         ('members', 'MemberV1'), ('visits', 'Visit');",
    )
    .unwrap();

    // A 50x50 grid (2500 members > one fetch chunk) with one visit each,
    // two extra visits for (1, 10), and one orphan visit. user_id 10 exists
    // in EVERY org — a single-column join would merge those groups.
    let txn = conn.transaction().unwrap();
    let mut visit_id = 0i64;
    for org in 0..50i64 {
        for user in 0..50i64 {
            txn.execute(
                "INSERT INTO members (org_id, user_id, role) VALUES (?1, ?2, 'member')",
                [org, user],
            )
            .unwrap();
            visit_id += 1;
            txn.execute(
                "INSERT INTO visits (id, org_id, user_id) VALUES (?1, ?2, ?3)",
                [visit_id, org, user],
            )
            .unwrap();
        }
    }
    for _ in 0..2 {
        visit_id += 1;
        txn.execute(
            "INSERT INTO visits (id, org_id, user_id) VALUES (?1, 1, 10)",
            [visit_id],
        )
        .unwrap();
    }
    txn.execute(
        "INSERT INTO visits (id, org_id, user_id) VALUES (?1, 999, 999)",
        [visit_id + 1],
    )
    .unwrap();
    txn.commit().unwrap();

    let graph = MigrationGraph::new(<(Up<MemberV2>,)>::to_edges()).unwrap();
    assert_eq!(SqliteRunner::new(&mut conn).up(&graph).unwrap(), 1);

    let (rows, total): (i64, i64) = conn
        .query_row("SELECT COUNT(*), SUM(visit_count) FROM members", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(rows, 2500, "one output row per member, orphan dropped");
    assert_eq!(total, 2502, "grid visits + the two extras; orphan dropped");
    let special: i64 = conn
        .query_row(
            "SELECT visit_count FROM members WHERE org_id = 1 AND user_id = 10",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(special, 3, "(1,10) got the extras; (2,10) etc. did not");
    let neighbor: i64 = conn
        .query_row(
            "SELECT visit_count FROM members WHERE org_id = 2 AND user_id = 10",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(neighbor, 1, "same user_id in another org stays separate");

    let frontier = SqliteRunner::new(&mut conn).frontier().unwrap();
    assert_eq!(
        frontier.get("members").map(String::as_str),
        Some("MemberV2")
    );
    assert_eq!(
        frontier.get("visits"),
        None,
        "visits consumed by the fan-in"
    );
}
