//! Full graph validation in const evaluation: every rule the runtime
//! validator enforces, checked during `cargo check` over a manifest of
//! migration types — the completion of what `const_frontier!` started.
//!
//! Manifest-path only, by necessity: CTFE runs before linking, so the
//! inventory registry is invisible to it. Registry-style projects keep the
//! runtime validator in a test (which also remains the diagnostic authority
//! everywhere — const panic messages are literal-only and cannot name the
//! culprit; the span points at the `const_migrations!` invocation).
//!
//! Implementation notes: the macro passes a capacity as a const-generic
//! argument (`3 * EDGES.len() + 1` — each edge contributes at most three
//! table refs), which makes fixed-size scratch arrays legal without
//! `generic_const_exprs`; all loops are `while` (iterators aren't const);
//! string comparison is byte-wise (`PartialEq` isn't const). One deliberate
//! difference from the runtime: listing the same migration twice is an
//! error here (the runtime dedups identical registrations by type identity,
//! which CTFE cannot observe).

use crate::source::TableRef;

/// One migration edge as const data, built by
/// [`const_migrations!`](crate::const_migrations) from associated consts.
#[derive(Clone, Copy)]
pub struct ConstEdge {
    pub from: &'static [TableRef],
    pub to: TableRef,
    pub to_generation: u32,
    pub from_min_generation: u32,
    pub from_max_generation: u32,
    pub reverse: bool,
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

/// The step (union-find root) that consumes `version`, or `usize::MAX` if no
/// forward edge consumes it.
const fn consuming_step(
    edges: &[ConstEdge],
    vname: &[&str],
    vcount: usize,
    parent: &mut [usize],
    version: &str,
) -> usize {
    let mut i = 0;
    while i < edges.len() {
        if !edges[i].reverse {
            let mut j = 0;
            while j < edges[i].from.len() {
                if str_eq(edges[i].from[j].version, version) {
                    let idx = index_of(vname, vcount, edges[i].from[0].version);
                    return uf_find(parent, idx);
                }
                j += 1;
            }
        }
        i += 1;
    }
    usize::MAX
}

/// Every graph rule, at const time. `CAP` must be at least the number of
/// distinct table refs the edges mention (the macro passes
/// `3 * EDGES.len() + 1`).
pub const fn validate<const CAP: usize>(edges: &[ConstEdge]) {
    // --- Generation witness, per edge (which also implies version-level
    // acyclicity per color: a cycle cannot carry a strictly monotone label).
    let mut i = 0;
    while i < edges.len() {
        let e = &edges[i];
        if e.reverse {
            assert!(
                e.to_generation < e.from_min_generation,
                "generation witness violated: a reverse migration's target GENERATION must be \
                 less than every source's"
            );
        } else {
            assert!(
                e.to_generation > e.from_max_generation,
                "generation witness violated: a forward migration's target GENERATION must be \
                 greater than every source's"
            );
        }
        i += 1;
    }

    // --- Producer uniqueness (forward) and duplicate reverse targets.
    let mut a = 0;
    while a < edges.len() {
        let mut b = a + 1;
        while b < edges.len() {
            if str_eq(edges[a].to.version, edges[b].to.version) {
                assert!(
                    edges[a].reverse || edges[b].reverse,
                    "a version is produced by more than one listed migration (or one migration \
                     is listed twice)"
                );
                assert!(
                    !(edges[a].reverse && edges[b].reverse),
                    "a version is the target of more than one listed reverse migration"
                );
            }
            b += 1;
        }
        a += 1;
    }

    // --- Intern forward source versions; union-find the step grouping
    // (edges sharing a source snapshot form one atomic step, transitively).
    let mut vname: [&str; CAP] = [""; CAP];
    let mut vcount: usize = 0;
    let mut i = 0;
    while i < edges.len() {
        if !edges[i].reverse {
            let mut j = 0;
            while j < edges[i].from.len() {
                let v = edges[i].from[j].version;
                if index_of(&vname, vcount, v) == vcount {
                    assert!(vcount < CAP, "internal: const validation capacity exceeded");
                    vname[vcount] = v;
                    vcount += 1;
                }
                j += 1;
            }
        }
        i += 1;
    }
    let mut parent: [usize; CAP] = [0; CAP];
    let mut i = 0;
    while i < CAP {
        parent[i] = i;
        i += 1;
    }
    let mut i = 0;
    while i < edges.len() {
        if !edges[i].reverse {
            let first = index_of(&vname, vcount, edges[i].from[0].version);
            let mut j = 1;
            while j < edges[i].from.len() {
                let other = index_of(&vname, vcount, edges[i].from[j].version);
                let (ra, rb) = (uf_find(&mut parent, first), uf_find(&mut parent, other));
                if ra != rb {
                    parent[ra] = rb;
                }
                j += 1;
            }
        }
        i += 1;
    }

    // --- Two forward edges in one atomic step targeting the same table.
    let mut a = 0;
    while a < edges.len() {
        if !edges[a].reverse {
            let ra = {
                let idx = index_of(&vname, vcount, edges[a].from[0].version);
                uf_find(&mut parent, idx)
            };
            let mut b = a + 1;
            while b < edges.len() {
                if !edges[b].reverse {
                    let rb = {
                        let idx = index_of(&vname, vcount, edges[b].from[0].version);
                        uf_find(&mut parent, idx)
                    };
                    assert!(
                        ra != rb || !str_eq(edges[a].to.table, edges[b].to.table),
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
    // version it consumes).
    let mut indeg: [u32; CAP] = [0; CAP];
    let mut i = 0;
    while i < edges.len() {
        if !edges[i].reverse {
            let target_idx = index_of(&vname, vcount, edges[i].to.version);
            if target_idx < vcount {
                let ts = uf_find(&mut parent, target_idx);
                indeg[ts] += 1;
            }
        }
        i += 1;
    }
    let mut total_steps = 0;
    let mut i = 0;
    while i < vcount {
        if uf_find(&mut parent, i) == i {
            total_steps += 1;
        }
        i += 1;
    }
    let mut done: [bool; CAP] = [false; CAP];
    let mut processed = 0;
    while processed < total_steps {
        // find an unprocessed step with indegree 0
        let mut next = CAP;
        let mut i = 0;
        while i < vcount {
            if uf_find(&mut parent, i) == i && !done[i] && indeg[i] == 0 {
                next = i;
                break;
            }
            i += 1;
        }
        assert!(
            next < CAP,
            "cycle among atomic steps: a Grouped migration consumes a version derived from \
             another version it consumes (snapshot contraction)"
        );
        done[next] = true;
        processed += 1;
        // decrement successors: every consumed target of this step's edges
        let mut i = 0;
        while i < edges.len() {
            if !edges[i].reverse {
                let root = {
                    let idx = index_of(&vname, vcount, edges[i].from[0].version);
                    uf_find(&mut parent, idx)
                };
                if root == next {
                    let target_idx = index_of(&vname, vcount, edges[i].to.version);
                    if target_idx < vcount {
                        let ts = uf_find(&mut parent, target_idx);
                        indeg[ts] -= 1;
                    }
                }
            }
            i += 1;
        }
    }

    // --- Ambiguous NAME claims: per physical table, at most one chain head
    // (a claimant not produced by a step that consumes another claimant).
    let mut nodes: [TableRef; CAP] = [TableRef { table: "", version: "" }; CAP];
    let mut ncount: usize = 0;
    let mut i = 0;
    while i < edges.len() {
        if !edges[i].reverse {
            let mut j = 0;
            // sources then target
            while j <= edges[i].from.len() {
                let r = if j < edges[i].from.len() { edges[i].from[j] } else { edges[i].to };
                let mut k = 0;
                let mut found = false;
                while k < ncount {
                    if str_eq(nodes[k].version, r.version) {
                        found = true;
                        break;
                    }
                    k += 1;
                }
                if !found {
                    assert!(ncount < CAP, "internal: const validation capacity exceeded");
                    nodes[ncount] = r;
                    ncount += 1;
                }
                j += 1;
            }
        }
        i += 1;
    }
    let mut n = 0;
    while n < ncount {
        let name = nodes[n].table;
        // only handle each table name once (first node carrying it)
        let mut seen_before = false;
        let mut p = 0;
        while p < n {
            if str_eq(nodes[p].table, name) {
                seen_before = true;
                break;
            }
            p += 1;
        }
        if !seen_before {
            let mut heads = 0;
            let mut v = 0;
            while v < ncount {
                if str_eq(nodes[v].table, name) {
                    // chained = some step produces v while consuming a
                    // claimant of `name`
                    let mut chained = false;
                    let mut e = 0;
                    while e < edges.len() && !chained {
                        if !edges[e].reverse && str_eq(edges[e].to.version, nodes[v].version) {
                            let step = {
                                let idx = index_of(&vname, vcount, edges[e].from[0].version);
                                uf_find(&mut parent, idx)
                            };
                            let mut e2 = 0;
                            while e2 < edges.len() && !chained {
                                if !edges[e2].reverse {
                                    let root2 = {
                                        let idx = index_of(
                                            &vname,
                                            vcount,
                                            edges[e2].from[0].version,
                                        );
                                        uf_find(&mut parent, idx)
                                    };
                                    if root2 == step {
                                        let mut f = 0;
                                        while f < edges[e2].from.len() {
                                            if str_eq(edges[e2].from[f].table, name) {
                                                chained = true;
                                                break;
                                            }
                                            f += 1;
                                        }
                                    }
                                }
                                e2 += 1;
                            }
                        }
                        e += 1;
                    }
                    if !chained {
                        heads += 1;
                    }
                }
                v += 1;
            }
            assert!(
                heads <= 1,
                "a physical table is claimed at ambiguous chain positions (two independent \
                 chain heads — e.g. two unrelated chains both claim the same table name)"
            );
        }
        n += 1;
    }

    // --- Reverse edges: each must mirror a forward step, and mirrors must
    // cover every source of the step (or none of them).
    let mut r = 0;
    while r < edges.len() {
        if edges[r].reverse {
            let step = consuming_step(edges, &vname, vcount, &mut parent, edges[r].to.version);
            assert!(
                step != usize::MAX,
                "a reverse migration's target is not consumed by any forward step (nothing to \
                 mirror)"
            );
            let mut f = 0;
            while f < edges[r].from.len() {
                let mut produced_by_step = false;
                let mut e = 0;
                while e < edges.len() {
                    if !edges[e].reverse {
                        let root = {
                            let idx = index_of(&vname, vcount, edges[e].from[0].version);
                            uf_find(&mut parent, idx)
                        };
                        if root == step && str_eq(edges[e].to.version, edges[r].from[f].version) {
                            produced_by_step = true;
                            break;
                        }
                    }
                    e += 1;
                }
                assert!(
                    produced_by_step,
                    "a reverse migration reads a version not produced by the step it reverses"
                );
                f += 1;
            }
        }
        r += 1;
    }
    // Coverage: any step with at least one mirror must have every source
    // version mirrored.
    let mut s = 0;
    while s < vcount {
        if uf_find(&mut parent, s) == s {
            let mut has_mirror = false;
            let mut r = 0;
            while r < edges.len() {
                if edges[r].reverse
                    && consuming_step(edges, &vname, vcount, &mut parent, edges[r].to.version)
                        == s
                {
                    has_mirror = true;
                    break;
                }
                r += 1;
            }
            if has_mirror {
                let mut e = 0;
                while e < edges.len() {
                    if !edges[e].reverse {
                        let root = {
                            let idx = index_of(&vname, vcount, edges[e].from[0].version);
                            uf_find(&mut parent, idx)
                        };
                        if root == s {
                            let mut f = 0;
                            while f < edges[e].from.len() {
                                let mut covered = false;
                                let mut r2 = 0;
                                while r2 < edges.len() {
                                    if edges[r2].reverse
                                        && str_eq(
                                            edges[r2].to.version,
                                            edges[e].from[f].version,
                                        )
                                    {
                                        covered = true;
                                        break;
                                    }
                                    r2 += 1;
                                }
                                assert!(
                                    covered,
                                    "down migrations cover only part of an atomic step's source \
                                     tables (reversal is per-step: every source must be \
                                     reconstructed)"
                                );
                                f += 1;
                            }
                        }
                    }
                    e += 1;
                }
            }
        }
        s += 1;
    }
}

/// Heads check over const edges (the `frontier:` section of
/// [`const_migrations!`](crate::const_migrations)): a version is a head iff
/// no forward edge consumes it; the declaration must be exactly the heads.
pub const fn check_heads(edges: &[ConstEdge], declared: &[TableRef]) {
    const fn consumed(edges: &[ConstEdge], version: &str) -> bool {
        let mut i = 0;
        while i < edges.len() {
            if !edges[i].reverse {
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
            if !edges[i].reverse && str_eq(edges[i].to.version, version) {
                return true;
            }
            i += 1;
        }
        false
    }

    let mut d = 0;
    while d < declared.len() {
        let pin = &declared[d];
        assert!(
            among_targets(edges, pin.version) || consumed(edges, pin.version),
            "declared frontier names a version that no listed migration mentions"
        );
        assert!(
            !consumed(edges, pin.version),
            "declared frontier pins a version that a listed migration consumes — not a head"
        );
        d += 1;
    }
    let mut t = 0;
    while t < edges.len() {
        if !edges[t].reverse && !consumed(edges, edges[t].to.version) {
            assert!(
                among(declared, edges[t].to.version),
                "a migration head is missing from the declared frontier"
            );
        }
        t += 1;
    }
}

/// Full graph validation — every runtime rule — during `cargo check`, over
/// a manifest of migration types. The manifest-style counterpart of putting
/// `MigrationGraph::from_registry()` in a unit test. An optional `frontier:`
/// section additionally asserts the declared heads (pass the app's gateway
/// aliases so the app's vocabulary and the assertion cannot drift).
///
/// ```ignore
/// typemigrate::const_migrations! {
///     up: [UserV2, UserV3, Address],
///     down: [UserV2],
///     frontier: [User, Book],
/// }
/// ```
///
/// Note: unlike runtime registration, listing one migration twice is an
/// error here (CTFE cannot observe type identity to dedup).
#[macro_export]
macro_rules! const_migrations {
    ( up: [ $($m:ty),* $(,)? ]
      $(, down: [ $($d:ty),* $(,)? ])?
      $(, frontier: [ $($f:ty),* $(,)? ])?
      $(,)? ) => {
        const _: () = {
            const EDGES: &[$crate::const_validate::ConstEdge] = &[
                $( $crate::const_validate::ConstEdge {
                    from: <<$m as $crate::Migrate>::From as $crate::Source>::TABLES,
                    to: $crate::table_ref::<$m>(),
                    to_generation: <$m as $crate::Table>::GENERATION,
                    from_min_generation:
                        <<$m as $crate::Migrate>::From as $crate::Source>::MIN_GENERATION,
                    from_max_generation:
                        <<$m as $crate::Migrate>::From as $crate::Source>::MAX_GENERATION,
                    reverse: false,
                }, )*
                $($( $crate::const_validate::ConstEdge {
                    from: <<$d as $crate::MigrateDown>::From as $crate::Source>::TABLES,
                    to: $crate::table_ref::<$d>(),
                    to_generation: <$d as $crate::Table>::GENERATION,
                    from_min_generation:
                        <<$d as $crate::MigrateDown>::From as $crate::Source>::MIN_GENERATION,
                    from_max_generation:
                        <<$d as $crate::MigrateDown>::From as $crate::Source>::MAX_GENERATION,
                    reverse: true,
                }, )*)?
            ];
            const CAP: usize = 3 * EDGES.len() + 1;
            $crate::const_validate::validate::<CAP>(EDGES);
            $(
                const DECLARED: &[$crate::TableRef] = &[ $( $crate::table_ref::<$f>(), )* ];
                $crate::const_validate::check_heads(EDGES, DECLARED);
            )?
        };
    };
}
