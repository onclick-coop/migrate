//! Database::VALID: a step cycle where the version graph is acyclic AND
//! every step's source set is an antichain — the recorded counterexample
//! (GRAPH-MODEL.md) to reducing the step-cycle check to any version-level
//! reachability test. S1 = {A,B} produces C (consumed by S2 = {C,D});
//! S2 produces B (consumed by S1). If the step-level check is ever
//! weakened to an antichain test, this fixture starts compiling.

use typemigrate::{Eq, Grouped, IntoRows, Migrate, Table};

#[allow(dead_code)]
#[derive(Table)]
#[table = "a"]
struct A {
    #[key]
    id: i64,
}
impl typemigrate::Generation for A {
    type After = typemigrate::Root;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "d"]
struct D {
    #[key]
    id: i64,
    c_id: i64,
}
impl typemigrate::Generation for D {
    type After = typemigrate::Root;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "b"]
struct B {
    #[key]
    id: i64,
    a_id: i64,
}
impl typemigrate::Generation for B {
    type After = D;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "c"]
struct C {
    #[key]
    id: i64,
}
impl typemigrate::Generation for C {
    type After = A;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "x"]
struct X {
    #[key]
    id: i64,
}
impl typemigrate::Generation for X {
    type After = (A, B);
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "y"]
struct Y {
    #[key]
    id: i64,
}
impl typemigrate::Generation for Y {
    type After = (C, D);
}

impl Migrate for X {
    type From = Grouped<A, B>;
    type On = Eq<a::id, b::a_id>;
    fn migrate(group: Grouped<A, B>) -> impl IntoRows<Self> {
        match group {
            Grouped::Matched(a, _) => Some(X { id: a.id }),
            Grouped::Orphans(_) => None,
        }
    }
}

impl Migrate for C {
    type From = A;
    type On = ();
    fn migrate(row: A) -> impl IntoRows<Self> {
        C { id: row.id }
    }
}

impl Migrate for Y {
    type From = Grouped<C, D>;
    type On = Eq<c::id, d::c_id>;
    fn migrate(group: Grouped<C, D>) -> impl IntoRows<Self> {
        match group {
            Grouped::Matched(c, _) => Some(Y { id: c.id }),
            Grouped::Orphans(_) => None,
        }
    }
}

impl Migrate for B {
    type From = D;
    type On = ();
    fn migrate(row: D) -> impl IntoRows<Self> {
        B {
            id: row.id,
            a_id: row.id,
        }
    }
}

struct BadDb;
impl typemigrate::Database for BadDb {
    type Backend = typemigrate::Sqlite;
    type Tables = (X, Y);
    type Migrations = (
        typemigrate::Up<X>,
        typemigrate::Up<C>,
        typemigrate::Up<Y>,
        typemigrate::Up<B>,
    );
}
const _: () = <BadDb as typemigrate::Database>::VALID;

fn main() {}
