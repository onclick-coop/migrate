//! Full graph validation in const evaluation: every rule the runtime
//! validator enforces, checked during `cargo check` — the engine behind
//! [`Database::VALID`](crate::Database::VALID).
//!
//! Type-level-list path only, by necessity: CTFE runs before linking, so
//! the inventory registry is invisible to it. Registry-style projects keep
//! the runtime validator in a test (which also remains the diagnostic
//! authority everywhere — const panic messages are literal-only and cannot
//! name the culprit).
//!
//! Implementation notes: scratch arrays are sized by the fixed module
//! consts [`CAP`]/`SWORDS`/`TWORDS` (fixed-size arrays are legal without
//! `generic_const_exprs`), but every loop is bounded by an ACTUAL count
//! (`edges.len()`, `vcount`, `scount`) — never by a capacity, which would
//! turn trivial passes into ~CAP² const-eval work. Identity is interned
//! once up front (versions and table names to indices, producers and steps
//! resolved into arrays), so every rule below the intern is integer/bitset
//! work: no repeated string scans, no repeated union-find. All loops are
//! `while` (iterators aren't const); string comparison is byte-wise
//! (`PartialEq` isn't const). One deliberate difference from the runtime:
//! listing the same migration twice is an error here (the runtime dedups
//! identical registrations by type identity, which CTFE cannot observe).

use crate::database::MAX_CONST_EDGES;
use crate::source::{TableRef, max_generation, min_generation};

/// Scratch capacity for version/table interning: every edge contributes at
/// most three table refs (binary `Grouped` sources plus one target), so the
/// distinct refs across [`MAX_CONST_EDGES`] edges fit here.
const CAP: usize = 3 * MAX_CONST_EDGES + 1;
/// Words per bitset row indexed by STEP (steps ≤ forward edges).
const SWORDS: usize = MAX_CONST_EDGES.div_ceil(64);
/// Words per bitset row indexed by interned TABLE NAME.
const TWORDS: usize = CAP.div_ceil(64);

/// One migration edge as const data, built by the
/// [`MigrationList`](crate::MigrationList) impls from associated consts.
/// Direction is derived from the endpoints' generations ([`is_forward`]/
/// [`is_reverse`]), exactly as the runtime graph derives it.
#[derive(Clone, Copy)]
pub struct ConstEdge {
    pub from: &'static [TableRef],
    pub to: TableRef,
}

/// Derived direction: the target's generation is strictly above every
/// source's. The const mirror of `MigrationEdge::color`.
const fn is_forward(e: &ConstEdge) -> bool {
    !e.from.is_empty() && e.to.generation > max_generation(e.from)
}

/// Derived direction: the target's generation is strictly below every
/// source's.
const fn is_reverse(e: &ConstEdge) -> bool {
    !e.from.is_empty() && e.to.generation < min_generation(e.from)
}

const fn str_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Index of `v` in `names[..count]`, or `count` if absent.
const fn index_of(names: &[&str], count: usize, v: &str) -> usize {
    let mut i = 0;
    while i < count {
        if str_eq(names[i], v) {
            return i;
        }
        i += 1;
    }
    count
}

const fn uf_find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        let grandparent = parent[parent[i]];
        parent[i] = grandparent;
        i = grandparent;
    }
    i
}

const fn bit_get(row: &[u64], i: usize) -> bool {
    row[i / 64] & (1 << (i % 64)) != 0
}

/// Interned identity for one edge list: version strings and table names to
/// indices, plus everything identity-shaped the rules consume — resolved
/// exactly once so the rules are pure integer/bitset passes.
struct Interned {
    vcount: usize,
    /// Interned table-name index per version.
    vtable: [usize; CAP],
    /// Forward edge producing each version, or `usize::MAX`. Double-assign
    /// IS the duplicate-producer error, so uniqueness holds by construction.
    producer: [usize; CAP],
    /// Reverse edge targeting each version, or `usize::MAX` (same trick).
    rev_producer: [usize; CAP],
    /// Whether a version appears in any FORWARD edge (source or target) —
    /// the claimant set for the name-ambiguity rule.
    fwd_mentioned: [bool; CAP],
    /// Dense step index consuming each version, or `usize::MAX` if no
    /// forward edge consumes it.
    vstep: [usize; CAP],
    /// Number of atomic steps (union-find classes over forward sources).
    scount: usize,
    /// Interned `to` version per edge.
    e_to: [usize; MAX_CONST_EDGES],
    /// Interned `from` versions per edge (`usize::MAX` = absent; sources
    /// are at most binary — `Grouped` joins are pairs).
    e_from: [[usize; 2]; MAX_CONST_EDGES],
    /// The step each FORWARD edge belongs to (`usize::MAX` for reverse).
    e_step: [usize; MAX_CONST_EDGES],
    /// Derived direction per edge.
    e_rev: [bool; MAX_CONST_EDGES],
}

const fn intern(edges: &[ConstEdge]) -> Interned {
    assert!(
        edges.len() <= MAX_CONST_EDGES,
        "internal: const validation capacity exceeded"
    );
    let mut ix = Interned {
        vcount: 0,
        vtable: [usize::MAX; CAP],
        producer: [usize::MAX; CAP],
        rev_producer: [usize::MAX; CAP],
        fwd_mentioned: [false; CAP],
        vstep: [usize::MAX; CAP],
        scount: 0,
        e_to: [usize::MAX; MAX_CONST_EDGES],
        e_from: [[usize::MAX; 2]; MAX_CONST_EDGES],
        e_step: [usize::MAX; MAX_CONST_EDGES],
        e_rev: [false; MAX_CONST_EDGES],
    };
    let mut vname: [&str; CAP] = [""; CAP];
    let mut vgen: [u32; CAP] = [0; CAP];
    let mut tname: [&str; CAP] = [""; CAP];
    let mut tcount: usize = 0;

    // --- Intern every table ref (both directions, sources and targets).
    // A version id is a single identity: re-encountering it with a
    // different generation or physical table means two types share one
    // VERSION_ID — surfaced here rather than corrupting the rules below.
    let mut e = 0;
    while e < edges.len() {
        ix.e_rev[e] = is_reverse(&edges[e]);
        assert!(
            edges[e].from.len() <= 2,
            "a migration source lists more than two tables (grouped sources are binary)"
        );
        let mut j = 0;
        while j <= edges[e].from.len() {
            let r = if j < edges[e].from.len() {
                &edges[e].from[j]
            } else {
                &edges[e].to
            };
            let v = index_of(&vname, ix.vcount, r.version);
            if v == ix.vcount {
                assert!(ix.vcount < CAP, "internal: const validation capacity exceeded");
                vname[v] = r.version;
                vgen[v] = r.generation;
                let t = index_of(&tname, tcount, r.table);
                if t == tcount {
                    tname[t] = r.table;
                    tcount += 1;
                }
                ix.vtable[v] = t;
                ix.vcount += 1;
            } else {
                assert!(
                    vgen[v] == r.generation && str_eq(tname[ix.vtable[v]], r.table),
                    "one version id appears with two generations or two physical tables (two \
                     types sharing a VERSION_ID? disambiguate with #[version(id = \"...\")])"
                );
            }
            if !ix.e_rev[e] {
                ix.fwd_mentioned[v] = true;
            }
            if j < edges[e].from.len() {
                ix.e_from[e][j] = v;
            } else {
                ix.e_to[e] = v;
            }
            j += 1;
        }
        e += 1;
    }

    // --- Producers, by construction: assigning twice IS the error.
    let mut e = 0;
    while e < edges.len() {
        let to = ix.e_to[e];
        if ix.e_rev[e] {
            assert!(
                ix.rev_producer[to] == usize::MAX,
                "a version is the target of more than one listed reverse migration"
            );
            ix.rev_producer[to] = e;
        } else {
            assert!(
                ix.producer[to] == usize::MAX,
                "a version is produced by more than one listed migration (or one migration is \
                 listed twice)"
            );
            ix.producer[to] = e;
        }
        e += 1;
    }

    // --- Step grouping: union-find over shared forward source versions,
    // then resolved ONCE into dense step indices (`vstep`, `e_step`).
    let mut parent: [usize; CAP] = [0; CAP];
    let mut i = 0;
    while i < CAP {
        parent[i] = i;
        i += 1;
    }
    let mut is_source: [bool; CAP] = [false; CAP];
    let mut e = 0;
    while e < edges.len() {
        if !ix.e_rev[e] {
            is_source[ix.e_from[e][0]] = true;
            if ix.e_from[e][1] != usize::MAX {
                is_source[ix.e_from[e][1]] = true;
                let (ra, rb) = (
                    uf_find(&mut parent, ix.e_from[e][0]),
                    uf_find(&mut parent, ix.e_from[e][1]),
                );
                if ra != rb {
                    parent[ra] = rb;
                }
            }
        }
        e += 1;
    }
    let mut step_of_root: [usize; CAP] = [usize::MAX; CAP];
    let mut v = 0;
    while v < ix.vcount {
        if is_source[v] {
            let root = uf_find(&mut parent, v);
            if step_of_root[root] == usize::MAX {
                step_of_root[root] = ix.scount;
                ix.scount += 1;
            }
            ix.vstep[v] = step_of_root[root];
        }
        v += 1;
    }
    let mut e = 0;
    while e < edges.len() {
        if !ix.e_rev[e] {
            ix.e_step[e] = ix.vstep[ix.e_from[e][0]];
        }
        e += 1;
    }
    ix
}

/// Every graph rule, at const time.
pub const fn validate(edges: &[ConstEdge]) {
    // --- Generation grading, per edge: every edge must be strictly forward
    // or strictly reverse (which also implies version-level acyclicity per
    // color: a cycle cannot carry a strictly monotone label). After this,
    // !e_rev == forward for every edge.
    let mut e = 0;
    while e < edges.len() {
        assert!(
            is_forward(&edges[e]) || is_reverse(&edges[e]),
            "generation witness violated: a migration's target GENERATION must be strictly \
             greater than every source's (forward) or strictly less (reverse)"
        );
        e += 1;
    }

    // Producer uniqueness and duplicate reverse targets are enforced by
    // construction inside the intern (double-assigning `producer[v]` /
    // `rev_producer[v]` is the panic).
    let ix = intern(edges);

    // --- Two forward edges in one atomic step targeting the same table.
    let mut a = 0;
    while a < edges.len() {
        if !ix.e_rev[a] {
            let mut b = a + 1;
            while b < edges.len() {
                if !ix.e_rev[b] {
                    assert!(
                        ix.e_step[a] != ix.e_step[b]
                            || ix.vtable[ix.e_to[a]] != ix.vtable[ix.e_to[b]],
                        "two migrations in one atomic step target the same physical table"
                    );
                }
                b += 1;
            }
        }
        a += 1;
    }

    // --- Step-level cycles (contraction can cycle even when versions
    // don't: a Grouped migration consuming a version derived from another
    // version it consumes). The version graph is graded — acyclic for free
    // — but steps merge generations, so this is the one real cycle check:
    // build step adjacency bitsets, Warshall-close, assert an empty
    // diagonal. NOTE: this is irreducible to any version-level test; in
    // particular "some step's source set is not an antichain" is NOT
    // equivalent (see the counterexample in GRAPH-MODEL.md, pinned by
    // const_step_cycle_antichain.rs).
    let mut reach: [[u64; SWORDS]; MAX_CONST_EDGES] = [[0; SWORDS]; MAX_CONST_EDGES];
    let mut e = 0;
    while e < edges.len() {
        if !ix.e_rev[e] {
            let consumer = ix.vstep[ix.e_to[e]];
            if consumer != usize::MAX {
                reach[ix.e_step[e]][consumer / 64] |= 1 << (consumer % 64);
            }
        }
        e += 1;
    }
    let mut k = 0;
    while k < ix.scount {
        let row_k = reach[k];
        let mut s = 0;
        while s < ix.scount {
            if bit_get(&reach[s], k) {
                let mut w = 0;
                while w < SWORDS {
                    reach[s][w] |= row_k[w];
                    w += 1;
                }
            }
            s += 1;
        }
        k += 1;
    }
    let mut s = 0;
    while s < ix.scount {
        assert!(
            !bit_get(&reach[s], s),
            "cycle among atomic steps: a Grouped migration consumes a version derived from \
             another version it consumes (snapshot contraction)"
        );
        s += 1;
    }

    // --- Ambiguous NAME claims: per physical table, at most one chain head
    // (a claimant not produced by a step that consumes another claimant —
    // with producer uniqueness, "consumes another claimant" is one bitset
    // probe against the producing step's consumed-table set).
    let mut step_consumes: [[u64; TWORDS]; MAX_CONST_EDGES] = [[0; TWORDS]; MAX_CONST_EDGES];
    let mut e = 0;
    while e < edges.len() {
        if !ix.e_rev[e] {
            let mut j = 0;
            while j < 2 && ix.e_from[e][j] != usize::MAX {
                let t = ix.vtable[ix.e_from[e][j]];
                step_consumes[ix.e_step[e]][t / 64] |= 1 << (t % 64);
                j += 1;
            }
        }
        e += 1;
    }
    let mut heads: [u32; CAP] = [0; CAP];
    let mut v = 0;
    while v < ix.vcount {
        if ix.fwd_mentioned[v] {
            let chained = ix.producer[v] != usize::MAX
                && bit_get(&step_consumes[ix.e_step[ix.producer[v]]], ix.vtable[v]);
            if !chained {
                heads[ix.vtable[v]] += 1;
                assert!(
                    heads[ix.vtable[v]] <= 1,
                    "a physical table is claimed at ambiguous chain positions (two independent \
                     chain heads — e.g. two unrelated chains both claim the same table name)"
                );
            }
        }
        v += 1;
    }

    // --- Down steps: reverse edges attach to the forward step consuming
    // their target, and validity is the negation identity — the down step's
    // incidence column is the forward step's negated (sources = the step's
    // targets, targets = the step's sources). Four faces, four asserts.
    let mut has_mirror: [bool; MAX_CONST_EDGES] = [false; MAX_CONST_EDGES];
    let mut rev_read: [bool; CAP] = [false; CAP];
    let mut r = 0;
    while r < edges.len() {
        if ix.e_rev[r] {
            let step = ix.vstep[ix.e_to[r]];
            assert!(
                step != usize::MAX,
                "a reverse migration's target is not consumed by any forward step (nothing to \
                 mirror)"
            );
            has_mirror[step] = true;
            let mut j = 0;
            while j < 2 && ix.e_from[r][j] != usize::MAX {
                let f = ix.e_from[r][j];
                assert!(
                    ix.producer[f] != usize::MAX && ix.e_step[ix.producer[f]] == step,
                    "a reverse migration reads a version not produced by the step it reverses"
                );
                rev_read[f] = true;
                j += 1;
            }
        }
        r += 1;
    }
    // Reconstruction face: a mirrored step's every source is some down's
    // target.
    let mut v = 0;
    while v < ix.vcount {
        if ix.vstep[v] != usize::MAX && has_mirror[ix.vstep[v]] {
            assert!(
                ix.rev_producer[v] != usize::MAX,
                "down migrations cover only part of an atomic step's source tables (reversal \
                 is per-step: every source must be reconstructed)"
            );
        }
        v += 1;
    }
    // Consumption face: a mirrored step's every target is some down's
    // source (an unread target would be dropped in the down swap without
    // any body seeing its rows — structural loss, never silent).
    let mut e = 0;
    while e < edges.len() {
        if !ix.e_rev[e] && has_mirror[ix.e_step[e]] {
            assert!(
                rev_read[ix.e_to[e]],
                "down migrations read only part of an atomic step's target tables (reversal \
                 is per-step: every produced version must be read back)"
            );
        }
        e += 1;
    }
}

/// Heads check over const edges (the `frontier:` section of
/// [`Database::VALID`](crate::Database::VALID)): a version is a head iff
/// no forward edge consumes it; the declaration must be exactly the heads.
pub const fn check_heads(edges: &[ConstEdge], declared: &[TableRef]) {
    const fn consumed(edges: &[ConstEdge], version: &str) -> bool {
        let mut i = 0;
        while i < edges.len() {
            if is_forward(&edges[i]) {
                let mut j = 0;
                while j < edges[i].from.len() {
                    if str_eq(edges[i].from[j].version, version) {
                        return true;
                    }
                    j += 1;
                }
            }
            i += 1;
        }
        false
    }
    const fn among(list: &[TableRef], version: &str) -> bool {
        let mut i = 0;
        while i < list.len() {
            if str_eq(list[i].version, version) {
                return true;
            }
            i += 1;
        }
        false
    }
    const fn among_targets(edges: &[ConstEdge], version: &str) -> bool {
        let mut i = 0;
        while i < edges.len() {
            if is_forward(&edges[i]) && str_eq(edges[i].to.version, version) {
                return true;
            }
            i += 1;
        }
        false
    }

    let mut d = 0;
    while d < declared.len() {
        let pin = &declared[d];
        // A pin is a head by one of two proofs: edges (a target no forward
        // step consumes — the migrated case), or position (generation 1 = a
        // root by the sentinel arithmetic — the zero-migration case; edges
        // prove roots by consumption, the declaration proves them by
        // position). A PRODUCED version still cannot be declared without
        // its history listed.
        assert!(
            among_targets(edges, pin.version)
                || consumed(edges, pin.version)
                || pin.generation == 1,
            "declared frontier names a produced version that no listed migration mentions"
        );
        assert!(
            !consumed(edges, pin.version),
            "declared frontier pins a version that a listed migration consumes — not a head"
        );
        d += 1;
    }
    let mut t = 0;
    while t < edges.len() {
        if is_forward(&edges[t]) && !consumed(edges, edges[t].to.version) {
            assert!(
                among(declared, edges[t].to.version),
                "a migration head is missing from the declared frontier"
            );
        }
        t += 1;
    }
}
