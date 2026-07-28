//! The worked journey on the D1 backend, end to end over real HTTP against
//! a fake D1 server: a local thread speaking the REST `/query` protocol
//! over in-memory rusqlite, faithful to D1's constraints — foreign keys
//! ALWAYS enforced (D1 cannot disable them), no `BEGIN`/`COMMIT` (rejected,
//! as D1 rejects them), each request's statements executed as one batch
//! transaction that rolls back entirely on failure. This exercises the
//! whole transactionless executor: immediate shadow fills, the buffered
//! swap+ledger flush with `defer_foreign_keys`, trash-rename drops, keyset
//! scans over HTTP, and the claim-row run lock.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

use serde_json::{Value as Json, json};
use typemigrate::{
    Backend, D1, D1Client, D1Runner, Down, Entity, Eq, Grouped, GroupedFk, Id, IntoRows, Migrate,
    MigrateDown, MigrateError, MigrationGraph, MigrationList, Table, Up, rusqlite,
};

// ---------------------------------------------------------------------------
// Fake D1 server

fn spawn_fake_d1() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        // D1 always enforces foreign keys; only deferral is available.
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            handle_request(stream, &conn);
        }
    });
    format!("http://127.0.0.1:{port}/query")
}

fn handle_request(mut stream: TcpStream, conn: &rusqlite::Connection) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
            break;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            content_length = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body).unwrap();
    let request: Json = serde_json::from_slice(&body).unwrap();
    let sql = request["sql"].as_str().unwrap_or_default();

    let response = execute_batch_txn(conn, sql);
    let body = response.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// D1 batch semantics: all statements in one transaction; the first failure
/// rolls back everything.
fn execute_batch_txn(conn: &rusqlite::Connection, sql: &str) -> Json {
    let txn = match conn.unchecked_transaction() {
        Ok(txn) => txn,
        Err(e) => return failure(&e.to_string()),
    };
    let mut results = Vec::new();
    for statement in sql.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let upper = statement.to_ascii_uppercase();
        if upper.starts_with("BEGIN") || upper.starts_with("COMMIT") {
            return failure("D1 does not support transactions");
        }
        match run_statement(&txn, statement) {
            Ok(rows) => results.push(json!({ "results": rows, "success": true })),
            Err(e) => return failure(&format!("{e} (statement: {statement})")),
        }
    }
    if let Err(e) = txn.commit() {
        return failure(&e.to_string());
    }
    json!({ "success": true, "errors": [], "result": results })
}

fn failure(message: &str) -> Json {
    json!({ "success": false, "errors": [{ "code": 7500, "message": message }], "result": [] })
}

fn run_statement(
    txn: &rusqlite::Transaction<'_>,
    statement: &str,
) -> Result<Vec<Json>, rusqlite::Error> {
    let mut stmt = txn.prepare(statement)?;
    let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let mut object = serde_json::Map::new();
        for (i, name) in names.iter().enumerate() {
            let value = match row.get_ref(i)? {
                rusqlite::types::ValueRef::Null => Json::Null,
                rusqlite::types::ValueRef::Integer(v) => json!(v),
                rusqlite::types::ValueRef::Real(v) => json!(v),
                rusqlite::types::ValueRef::Text(v) => {
                    json!(String::from_utf8_lossy(v).to_string())
                }
                rusqlite::types::ValueRef::Blob(_) => Json::Null,
            };
            object.insert(name.clone(), value);
        }
        out.push(Json::Object(object));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// The journey fixture (same shape as sqlite_e2e)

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
    #[allow(dead_code)]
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

// ---------------------------------------------------------------------------
// Helpers over the wire

fn q(client: &mut D1Client, sql: &str) -> Vec<serde_json::Map<String, Json>> {
    let mut rows = Vec::new();
    <D1 as Backend>::conn_query_each(client, sql, &[], &mut |row| {
        rows.push(row.clone());
        Ok(())
    })
    .unwrap();
    rows
}

fn adopt_items_at_v1(client: &mut D1Client) {
    D1Runner::new(client).ensure_ledger().unwrap();
    <D1 as Backend>::conn_batch(
        client,
        &<D1 as Backend>::create_table_sql(&ItemV1::schema(), None, &[]),
    )
    .unwrap();
    <D1 as Backend>::conn_batch(
        client,
        "INSERT INTO _typemigrate_frontier (table_name, version) VALUES ('items', 'ItemV1');\n\
         INSERT INTO items (id, name, tag_csv) VALUES \
         (1, 'hammer', 'tool,heavy'), (2, 'feather', ''), (3, 'saw', 'tool')",
    )
    .unwrap();
}

// ---------------------------------------------------------------------------

#[test]
fn d1_end_to_end() {
    let endpoint = spawn_fake_d1();
    let mut client = D1Client::with_endpoint(endpoint, "test-token");
    adopt_items_at_v1(&mut client);

    let graph = split_graph();
    assert_eq!(D1Runner::new(&mut client).up(&graph).unwrap(), 2);

    let tags = q(&mut client, "SELECT COUNT(*) AS n FROM tags");
    assert_eq!(tags[0]["n"], json!(3));
    let label = q(&mut client, "SELECT label FROM items WHERE id = 1");
    assert_eq!(label[0]["label"], json!("hammer"));

    // D1 always enforces FKs: the orphan insert's request-transaction fails.
    let orphan = <D1 as Backend>::conn_batch(
        &mut client,
        "INSERT INTO tags (id, item_id, word) VALUES (999, 404, 'ghost')",
    );
    assert!(orphan.is_err(), "FK constraint rejects orphan rows");

    let graph = full_graph();
    assert_eq!(D1Runner::new(&mut client).up(&graph).unwrap(), 1);

    let rows = q(&mut client, "SELECT id, tag_count FROM items ORDER BY id");
    let counts: Vec<(i64, i64)> = rows
        .iter()
        .map(|r| (r["id"].as_i64().unwrap(), r["tag_count"].as_i64().unwrap()))
        .collect();
    assert_eq!(counts, vec![(1, 2), (2, 0), (3, 1)]);

    let tags_table = q(
        &mut client,
        "SELECT COUNT(*) AS n FROM sqlite_master WHERE type = 'table' AND name = 'tags'",
    );
    assert_eq!(tags_table[0]["n"], json!(0), "fan-in drops the child table");
    // The swap rename carried the FK clause to the final name while tags
    // was still live (phase 1) — verify no clause ever pointed at a shadow.
    let stranded = q(
        &mut client,
        "SELECT COUNT(*) AS n FROM sqlite_master WHERE sql LIKE '%__next%'",
    );
    assert_eq!(stranded[0]["n"], json!(0), "no schema references a shadow");

    let frontier = D1Runner::new(&mut client).frontier().unwrap();
    assert_eq!(frontier.get("items").map(String::as_str), Some("ItemV4"));
    assert_eq!(frontier.get("tags"), None);

    assert_eq!(D1Runner::new(&mut client).up(&graph).unwrap(), 0);

    // The claim-row lock was released after every run.
    let lock = q(&mut client, "SELECT COUNT(*) AS n FROM _typemigrate_lock");
    assert_eq!(lock[0]["n"], json!(0));
}

#[test]
fn d1_down_and_reapply() {
    let endpoint = spawn_fake_d1();
    let mut client = D1Client::with_endpoint(endpoint, "test-token");
    adopt_items_at_v1(&mut client);

    let graph = split_graph();
    assert_eq!(D1Runner::new(&mut client).up(&graph).unwrap(), 2);

    let mut runner = D1Runner::new(&mut client);
    let plan = runner
        .plan_down(&graph, typemigrate::DownTo::LastRun)
        .unwrap();
    assert_eq!(plan.entries.len(), 2);
    assert_eq!(runner.run_down(&graph, &plan).unwrap(), 2);

    let row = q(&mut client, "SELECT name, tag_csv FROM items WHERE id = 1");
    assert_eq!(row[0]["name"], json!("hammer"));
    assert_eq!(row[0]["tag_csv"], json!("heavy,tool"));

    let frontier = D1Runner::new(&mut client).frontier().unwrap();
    assert_eq!(frontier.get("items").map(String::as_str), Some("ItemV1"));

    assert_eq!(D1Runner::new(&mut client).up(&graph).unwrap(), 2);
    let frontier = D1Runner::new(&mut client).frontier().unwrap();
    assert_eq!(frontier.get("tags").map(String::as_str), Some("Tag"));
}
