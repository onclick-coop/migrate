//! The worked journey on the SQLite backend, end to end against in-memory
//! databases (no service, no env gating): adopt a root with data, a 1:1
//! step, a split step fanning out an FK child, a `GroupedFk` fan-in, and a
//! down walk. Everything goes through the derive — this is also the
//! backend-parity test for the generic codecs, the keyset merge-join scans,
//! STRICT tables, and the pragma FK strategy (orphan inserts rejected by
//! the database, exactly as on Postgres).

use typemigrate::{
    Backend, Down, Entity, Eq, Grouped, GroupedFk, Id, IntoRows, Migrate, MigrateDown,
    MigrateError, MigrationGraph, MigrationList, Sqlite, SqliteRunner, Table, Up, rusqlite,
};

struct Items;
impl Entity for Items {
    type Raw = i64;
}
struct Tags;
impl Entity for Tags {
    type Raw = i64;
}

#[derive(Table)]
#[table = "items"]
struct ItemV1 {
    #[key]
    id: Id<Items>,
    name: String,
    tag_csv: String,
}
impl typemigrate::Generation for ItemV1 {
    type After = typemigrate::Root;
}

#[derive(Table)]
#[table = "items"]
struct ItemV2 {
    #[key]
    id: Id<Items>,
    label: String,
    tag_csv: String,
}
impl typemigrate::Generation for ItemV2 {
    type After = ItemV1;
}

#[derive(Table)]
#[table = "items"]
struct ItemV3 {
    #[key]
    id: Id<Items>,
    label: String,
}
impl typemigrate::Generation for ItemV3 {
    type After = ItemV2;
}

#[derive(Table)]
#[table = "tags"]
struct Tag {
    #[key]
    #[allow(dead_code)] // written to the DB, never read back in this test
    id: Id<Tags>,
    #[references(ItemV3)]
    item_id: Id<Items>,
    word: String,
}
impl typemigrate::Generation for Tag {
    type After = ItemV2;
}

#[derive(Table)]
#[table = "items"]
struct ItemV4 {
    #[key]
    id: Id<Items>,
    label: String,
    tag_count: i64,
}
impl typemigrate::Generation for ItemV4 {
    type After = ItemV3;
}

impl Migrate for ItemV2 {
    type From = ItemV1;
    type On = ();
    fn migrate(item: ItemV1) -> impl IntoRows<Self> {
        ItemV2 {
            id: item.id,
            label: item.name,
            tag_csv: item.tag_csv,
        }
    }
}

impl MigrateDown for ItemV1 {
    type From = ItemV2;
    type On = ();
    fn migrate_down(item: ItemV2) -> impl IntoRows<Self> {
        ItemV1 {
            id: item.id,
            name: item.label,
            tag_csv: item.tag_csv,
        }
    }
}

impl Migrate for ItemV3 {
    type From = ItemV2;
    type On = ();
    fn migrate(item: ItemV2) -> impl IntoRows<Self> {
        ItemV3 {
            id: item.id,
            label: item.label,
        }
    }
}

/// Fan-out: one tag row per CSV word, deterministic ids.
impl Migrate for Tag {
    type From = ItemV2;
    type On = ();
    fn migrate(item: ItemV2) -> impl IntoRows<Self> {
        item.tag_csv
            .split(',')
            .filter(|w| !w.is_empty())
            .enumerate()
            .map(|(i, word)| Tag {
                id: Id(item.id.0 * 100 + i as i64),
                item_id: Id(item.id.0),
                word: word.to_string(),
            })
            .collect::<Vec<_>>()
    }
}

/// Down for the split step: rejoin tags into the CSV via the total group
/// join — the orphan arm is where loss is decided (here: assert the FK
/// invariant, aborting the step).
impl MigrateDown for ItemV2 {
    type From = Grouped<ItemV3, Tag>;
    type On = Eq<item_v3::id, tag::item_id>;
    fn migrate_down(group: Grouped<ItemV3, Tag>) -> impl IntoRows<Self> {
        match group {
            Grouped::Matched(item, tags) => {
                let mut words: Vec<String> = tags.into_iter().map(|t| t.word).collect();
                words.sort();
                Ok(ItemV2 {
                    id: item.id,
                    label: item.label,
                    tag_csv: words.join(","),
                })
            }
            Grouped::Orphans(tags) => Err(MigrateError::new(format!(
                "orphan tags despite FK: {} rows",
                tags.len()
            ))),
        }
    }
}

/// FK-backed fan-in: no match, no orphan arm — the constraint the database
/// enforces continuously is the evidence that deletes the arm.
impl Migrate for ItemV4 {
    type From = GroupedFk<ItemV3, Tag>;
    type On = Eq<item_v3::id, tag::item_id>;
    fn migrate(GroupedFk(item, tags): GroupedFk<ItemV3, Tag>) -> impl IntoRows<Self> {
        ItemV4 {
            id: item.id,
            label: item.label,
            tag_count: tags.len() as i64,
        }
    }
}

type SplitList = (Up<ItemV2>, Up<ItemV3>, Up<Tag>, Down<ItemV1>, Down<ItemV2>);

fn split_graph() -> MigrationGraph {
    MigrationGraph::new(SplitList::to_edges()).unwrap()
}

fn full_graph() -> MigrationGraph {
    MigrationGraph::new(<(Up<ItemV4>, SplitList)>::to_edges()).unwrap()
}

/// Adoption: the pre-typemigrate table exists with data; claim it on the
/// frontier at its current version.
fn adopt_items_at_v1(conn: &mut rusqlite::Connection) {
    SqliteRunner::new(conn).ensure_ledger().unwrap();
    conn.execute_batch(&format!(
        "{};",
        <Sqlite as Backend>::create_table_sql(&ItemV1::schema(), None, &[])
    ))
    .unwrap();
    conn.execute(
        "INSERT INTO _typemigrate_frontier (table_name, version) VALUES ('items', 'ItemV1')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO items (id, name, tag_csv) VALUES \
         (1, 'hammer', 'tool,heavy'), (2, 'feather', ''), (3, 'saw', 'tool')",
        [],
    )
    .unwrap();
}

#[test]
fn sqlite_end_to_end() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    adopt_items_at_v1(&mut conn);

    // Phase 1: 1:1 rename step + split step (items rewritten, tags fanned
    // out with a live FOREIGN KEY into items).
    let graph = split_graph();
    assert_eq!(SqliteRunner::new(&mut conn).up(&graph).unwrap(), 2);

    let tag_rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM tags", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tag_rows, 3, "hammer fans out 2 tags, saw 1, feather 0");
    let label: String = conn
        .query_row("SELECT label FROM items WHERE id = 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(label, "hammer");

    // The FK is real: an orphan insert is rejected BY THE DATABASE (app
    // connections enable enforcement; SQLite ships it off per connection).
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    let orphan = conn.execute(
        "INSERT INTO tags (id, item_id, word) VALUES (999, 404, 'ghost')",
        [],
    );
    assert!(orphan.is_err(), "FK constraint rejects orphan rows");

    // Phase 2: FK-backed fan-in — consumes items AND tags, drops tags.
    let graph = full_graph();
    assert_eq!(SqliteRunner::new(&mut conn).up(&graph).unwrap(), 1);

    let counts: Vec<(i64, i64)> = conn
        .prepare("SELECT id, tag_count FROM items ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(counts, vec![(1, 2), (2, 0), (3, 1)]);
    let tags_table: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'tags'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tags_table, 0, "fan-in drops the consumed child table");

    let frontier = SqliteRunner::new(&mut conn).frontier().unwrap();
    assert_eq!(frontier.get("items").map(String::as_str), Some("ItemV4"));
    assert_eq!(frontier.get("tags"), None);

    // Idempotence: nothing pending.
    assert_eq!(SqliteRunner::new(&mut conn).up(&graph).unwrap(), 0);
}

#[test]
fn sqlite_down_and_reapply() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    adopt_items_at_v1(&mut conn);

    let graph = split_graph();
    assert_eq!(SqliteRunner::new(&mut conn).up(&graph).unwrap(), 2);

    // Both steps were one run; LastRun unwinds them in reverse log order
    // (the split rejoins the CSV through the merge-join, then the rename
    // reverts). History is appended, never deleted.
    let mut runner = SqliteRunner::new(&mut conn);
    let plan = runner
        .plan_down(&graph, typemigrate::DownTo::LastRun)
        .unwrap();
    assert_eq!(plan.entries.len(), 2);
    assert_eq!(runner.run_down(&graph, &plan).unwrap(), 2);

    let (name, csv): (String, String) = conn
        .query_row("SELECT name, tag_csv FROM items WHERE id = 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(name, "hammer");
    assert_eq!(
        csv, "heavy,tool",
        "rejoined (sorted) through the group join"
    );

    let frontier = SqliteRunner::new(&mut conn).frontier().unwrap();
    assert_eq!(frontier.get("items").map(String::as_str), Some("ItemV1"));

    // Re-apply forward: the round trip is replayable.
    assert_eq!(SqliteRunner::new(&mut conn).up(&graph).unwrap(), 2);
    let frontier = SqliteRunner::new(&mut conn).frontier().unwrap();
    assert_eq!(frontier.get("tags").map(String::as_str), Some("Tag"));
}

/// STRICT tables restore type enforcement (SQLite's affinity is otherwise
/// advisory): inserting a TEXT into the INTEGER tag_count fails.
#[test]
fn sqlite_strict_tables_enforce_kinds() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(&format!(
        "{};",
        <Sqlite as Backend>::create_table_sql(&ItemV4::schema(), None, &[])
    ))
    .unwrap();
    let bad = conn.execute(
        "INSERT INTO items (id, label, tag_count) VALUES (1, 'x', 'not a number')",
        [],
    );
    assert!(bad.is_err(), "STRICT rejects mistyped values");
}
