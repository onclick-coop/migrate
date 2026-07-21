# typemigrate

Type-safe Postgres migrations for Rust: tables are versioned structs,
migrations are trait impls that transform rows in ordinary Rust, and **all
orchestration is derived from the graph of impls — never declared**.

```rust
use typemigrate::{Entity, Id, IntoRows, Migrate, MigrationGraph, Runner, Table, migration};

struct Users;
impl Entity for Users { type Raw = i64; }

#[derive(Table)]
#[root]                      // chain root: created at genesis
#[table = "users"]
struct UserV1 {
    #[key]
    id: Id<Users>,
    name: String,
}

#[derive(Table)]
#[table = "users"]
struct UserV2 {
    #[key]
    id: Id<Users>,
    name: String,
    display_name: String,
}

#[migration]                 // writing the impl IS the registration
impl Migrate for UserV2 {
    type From = UserV1;
    type On = ();
    fn migrate(row: UserV1) -> impl IntoRows<Self> {
        UserV2 { id: row.id, display_name: row.name.to_uppercase(), name: row.name }
    }
}

let graph = MigrationGraph::from_registry()?;   // validated before touching the DB
Runner::new(&mut client).up(&graph)?;           // streamed, atomic per step
```

No SQL generation, no schema diffing, no migration files: a migration body is
a pure Rust function over one row (or one joined group) at a time —
unit-testable without a database — and the runner owns all streaming
(server-side cursors in, binary `COPY` out, one transaction per atomic step,
shadow tables + atomic swap). The cost model is deliberate: every step is a
full-table rewrite, and `COPY` makes that an engineering fact (~200k rows/s
written; a measured 28× over row-at-a-time inserts).

## The design principle

Invariants belong as high in this hierarchy as possible — **type system >
const eval > unit tests > runtime** — and each guarantee lives at its provable
ceiling:

| Guarantee | Enforced at | Mechanism |
|---|---|---|
| app code uses only live table shapes | compile | frontier-config gateway (module visibility) |
| join keys exist, type-match, are unique | compile | column marker types, `Eq`, `Unique` evidence |
| ids don't cross entities | compile | `Id<Users> ≠ Id<Books>` (same wire type) |
| one producer per version struct | compile | trait coherence (`Migrate` is one impl per type) |
| version-level migration cycles | `cargo check` | generation witness (checked local certificate) |
| every graph rule (list style) | `cargo check` | `Database::VALID` — full validation in const eval, forced by `Migrator::new` |
| every graph rule (registry style) | CI | `MigrationGraph::from_registry()` in a test |
| declared frontier == database | runtime (startup) | `Runner::check_frontier` |
| database reality (locks, swaps, ledger) | runtime | the runner |

The "must NOT compile" half of every claim is pinned by a trybuild suite
(20 compile-fail cases).

## Feature tour

- **2-colored migration graph.** Forward (`Migrate`) and reverse
  (`MigrateDown`) edges; atomic steps, ordering, `CREATE`s, `DROP`s, and
  reversibility are all computed. Validation fails before the database is
  ever touched.
- **Total group joins.** Fan-in/fan-out via `Grouped<A, B>` — a streaming
  merge-join (one group in memory at a time) whose only shape is the *total*
  one: match exhaustiveness forces the orphan arm, so **any data loss is a
  written, greppable line of code**, never runner policy.
- **Cardinality by return type.** `Self` (map), `Option<Self>` (filter),
  `Vec<Self>` (fan-out), `Result<_, MigrateError>` (assert an invariant,
  abort the step, roll back).
- **Append-only ledger.** History is never deleted — a rollback *appends* a
  `down` row. Code edits after application are detected by hash and warned
  about, never re-run. There is no global DB version: state is a
  per-table frontier vector, and "release N" lives in your git history.
- **Declarative rollback.** `Target::heads().pin::<UserV2>()` or
  `Target::exactly::<(User, Book)>()` (the frontier config itself as the
  target) → an inspectable `SyncPlan` (what unwinds, what applies, projected
  end state) → `run_sync`. Deploying an old commit and syncing to *its*
  declaration is rollback.
- **The frontier config.** One `pub use` block declares what's live; it
  gates app code at compile time, is asserted against the graph's heads at
  `cargo check` (manifest) or CI (registry), against the live database at
  startup, and drives sync. One tuple, four consumers — it cannot go stale
  quietly in any direction.
- **Unopinionated about values.** Ids are ordinary fields; how you mint them
  is your business. The framework's opinions are about structure.

## Two registration styles

- **Registry** (`#[migration]` + `MigrationGraph::from_registry()`): nothing
  can be forgotten — writing the impl is the registration. Graph rules run
  in CI via a unit test.
- **Database** (`impl Database` with a type-level `Migrations` list): a hand-kept list,
  in exchange for the *full rule set at `cargo check`* and rustc-checked
  name collisions. Also the fallback for targets without linker-section
  support.

Both feed the same graph, runner, and validation.

## Status

Pre-1.0, Postgres-only (by design: transactional DDL is what makes the
atomic-swap model work). v1 is feature-complete; see `PLAN.md` for the full
design record — every decision, rejected alternative, and open question is
written down there.

Deliberate non-goals: SQL generation / schema diffing (the expressiveness of
arbitrary Rust is the point), blessed id-generation patterns, loss policies
in the runner.

## Development

```bash
# unit + graph tests (no database needed)
cargo test --workspace

# end-to-end tests against a disposable Postgres
docker run -d --rm --name typemigrate-pg -e POSTGRES_PASSWORD=typemigrate \
  -p 5433:5432 postgres:16-alpine
TYPEMIGRATE_TEST_DB="postgres://postgres:typemigrate@localhost:5433/postgres" \
  cargo test --workspace

# throughput smoke (opt-in, ~300k rows)
TYPEMIGRATE_BULK=1 TYPEMIGRATE_TEST_DB=... cargo test bulk -- --nocapture

# interactive playground (gateway + frontier checks + app demo)
cargo run -p typemigrate --example playground -- reset
cargo run -p typemigrate --example playground
```

After a toolchain upgrade, re-bless the compile-fail suite with
`TRYBUILD=overwrite cargo test -p typemigrate --test compile_fail`.

## License

MIT OR Apache-2.0
