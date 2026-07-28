//! Database::VALID: the step-contraction cycle (A->B, B->C, {A,C}->D) —
//! version-level acyclic (monotone generations pass), but grouping welds
//! {A, C} into one step that transitively needs its own output.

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
#[table = "b"]
struct B {
    #[key]
    id: i64,
}
impl typemigrate::Generation for B {
    type After = A;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "c"]
struct C {
    #[key]
    id: i64,
    a_id: i64,
}
impl typemigrate::Generation for C {
    type After = B;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "d"]
struct D {
    #[key]
    id: i64,
}
impl typemigrate::Generation for D {
    type After = typemigrate::Root;
    const VALUE: u32 = 4;
}

impl Migrate for B {
    type From = A;
    type On = ();
    fn migrate(row: A) -> impl IntoRows<Self> {
        B { id: row.id }
    }
}

impl Migrate for C {
    type From = B;
    type On = ();
    fn migrate(row: B) -> impl IntoRows<Self> {
        C { id: row.id, a_id: row.id }
    }
}

impl Migrate for D {
    type From = Grouped<A, C>;
    type On = Eq<a::id, c::a_id>;
    fn migrate(group: Grouped<A, C>) -> impl IntoRows<Self> {
        match group {
            Grouped::Matched(a, _) => Some(D { id: a.id }),
            Grouped::Orphans(_) => None,
        }
    }
}

struct BadDb;
impl typemigrate::Database for BadDb {
    type Backend = typemigrate::Sqlite;
    type Tables = (D,);
    type Migrations = (typemigrate::Up<B>, typemigrate::Up<C>, typemigrate::Up<D>);
}
const _: () = <BadDb as typemigrate::Database>::VALID;

fn main() {}
