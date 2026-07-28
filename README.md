# typemigrate

Type-safe database migrations for Rust — **Postgres, SQLite, and Cloudflare
D1** — where tables are versioned structs, migrations are trait impls that
transform rows in ordinary Rust, and **all orchestration is derived from the
graph of impls — never declared**.

```rust
use typemigrate::{
    Database, Entity, Generation, Id, IntoRows, Migrate, Migrator, Postgres, Root, Table, Up,
};

struct Users;
impl Entity for Users { type Raw = i64; }

#[derive(Table)]
#[table = "users"]
struct UserV1 {
    #[key]
    id: Id<Users>,
    name: String,
}
// Position in history is a one-line trait impl; chains ground at the
// primordial Root sentinel (a fan-in writes `type After = (A, B)`).
impl Generation for UserV1 { type After = Root; }

#[derive(Table)]
#[table = "users"]
struct UserV2 {
    #[key]
    id: Id<Users>,
    name: String,
    display_name: String,
}
impl Generation for UserV2 { type After = UserV1; }

impl Migrate for UserV2 {
    type From = UserV1;
    type On = ();
    fn migrate(row: UserV1) -> impl IntoRows<Self> {
        UserV2 { id: row.id, display_name: row.name.to_uppercase(), name: row.name }
    }
}

struct AppDb;                // one nameable identity per database
impl Database for AppDb {
    type Backend = Postgres;
    type Tables = (UserV2,);            // the declared frontier
    type Migrations = (Up<UserV2>,);    // the manifest, as a type
}
// Database::VALID already ran the FULL graph rule set during cargo check.

Migrator::<AppDb>::new(&mut client)?.up()?;     // streamed, atomic per step
```

No SQL generation, no schema diffing, no migration files: a migration body is
a pure Rust function over one row (or one joined group) at a time —
unit-testable without a database — and the runner owns all streaming per
backend (Postgres: server-side cursors in, binary `COPY` out; SQLite: keyset
scans + prepared inserts; D1: chunked HTTP with an atomic batch swap), one
transaction per atomic step, shadow tables + atomic swap. The cost model is
deliberate: every step is a full-table rewrite, and `COPY` makes that an
engineering fact (~200k rows/s written; a measured 28× over row-at-a-time
inserts).

## The design principle

Invariants belong as high in this hierarchy as possible — **type system >
const eval > unit tests > runtime** — and each guarantee lives at its provable
ceiling:

| Guarantee | Enforced at | Mechanism |
|---|---|---|
| app code uses only live table shapes | compile | frontier-config gateway (module visibility) |
| join keys exist, type-match, are unique | compile | column marker types, `Eq`, `Unique` evidence (composite keys join on marker *tuples*) |
| FK-joined groups cannot have orphans | compile | `#[references]` evidence + `GroupedFk` — the orphan arm is statically deleted |
| ids don't cross entities | compile | `Id<Users> ≠ Id<Books>` (same wire type) |
| one producer per version struct | compile | trait coherence (`Migrate` is one impl per type) |
| databases cannot be cross-wired | compile | `Migrator<Db>` — graph, frontier, prefix, and connection type all come from `Db` |
| version-level migration cycles | `cargo check` | `Generation` chains ground at the `Root` sentinel; a cycle is a cyclic constant (E0391) |
| every graph rule + frontier == heads | `cargo check` | `Database::VALID` — full validation in const eval, forced by `Migrator::new` |
| every graph rule (registry style) | CI | `MigrationGraph::from_registry()` in a test |
| declared frontier == database | runtime (startup) | `Migrator::check_frontier` |
| database reality (locks, swaps, ledger) | runtime | the runner |

The "must NOT compile" half of every claim is pinned by a trybuild suite
(30 compile-fail cases).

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
- **The `Database` type.** One marker per database ties backend + declared
  frontier + migration list + ledger prefix into a single identity: the
  gateway aliases gate app code at compile time, `Database::VALID` asserts
  the frontier against the graph's heads at `cargo check`,
  `Migrator::check_frontier` asserts it against the live database at
  startup, and `plan_sync_to_declared` drives sync from it. One declaration,
  four consumers — it cannot go stale quietly in any direction. Multiple
  databases in one application are distinct, non-mixable types.
- **Three backends, one derive.** Postgres, SQLite (rusqlite, `STRICT`
  tables), and Cloudflare D1 (the SQLite dialect over the REST API, swap
  flushed as one atomic batch). Codecs are generic over the backend; user
  code never changes.
- **Per-column DDL with evidence.** `#[default(..)]` (Rust values, rendered
  per backend, type-checked at `cargo check`), `#[unique]`, and
  `#[references(Parent)]` each emit constraint + compile-time evidence from
  one token. Composite `#[key]`s, `#[unique_index]`, and a type-safe
  `TableIndexes` trait (declared indexes survive every rewrite; undeclared
  ones die with the dropped table — declaration is the source of truth).
- **Unopinionated about values.** Ids are ordinary fields; how you mint them
  is your business. The framework's opinions are about structure.

## Two registration styles

- **Database** (`impl Database` with a type-level `Migrations` list — the
  recommended path): a hand-kept list, in exchange for the *full rule set at
  `cargo check`* (`Database::VALID`, unskippable), database identity, and
  rustc-checked name collisions. Lists nest, so manifests scale by grouping.
- **Registry** (`#[migration]` + `MigrationGraph::from_registry()`): nothing
  can be forgotten — writing the impl is the registration — and edited-
  after-apply drift is detected by `code_hash`. Graph rules run in CI via a
  unit test (the linker-section registry is invisible to const eval).

Both feed the same graph, runner, and validation.

## Status

Pre-1.0. Backends: Postgres, SQLite, and Cloudflare D1 (run migrations from
a deploy machine against the REST API; D1's missing interactive transactions
are absorbed by the crash model — shadow fills are restart-safe and the
swap+ledger flushes as one atomic batch). See `PLAN.md` for the full design
record — every decision, rejected alternative, and open question is written
down there.

Deliberate non-goals: SQL generation / schema diffing (the expressiveness of
arbitrary Rust is the point), blessed id-generation patterns, loss policies
in the runner.

## Development

```bash
# unit + graph tests, plus SQLite/D1 e2e suites (no services needed —
# in-memory SQLite and a protocol-faithful fake D1 server)
cargo test --workspace

# Postgres end-to-end tests against a disposable container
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

The compile-fail suite's blessed stderr is toolchain-specific, so CI runs
it as a separate job on a pinned toolchain (everything else tracks
`@stable`); the `rust-src` component must be installed (without core's
sources, rustc renders const panics differently). To upgrade the pin: bump
it in `.github/workflows/ci.yml`, `rustup update` locally, re-bless with
`TRYBUILD=overwrite cargo test -p typemigrate --test compile_fail`, and
commit both together.

## License

MIT — see [LICENSE](LICENSE).
