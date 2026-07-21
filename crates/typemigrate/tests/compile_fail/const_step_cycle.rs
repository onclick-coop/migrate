//! Database::VALID: the step-contraction cycle (A->B, B->C, {A,C}->D) —
//! version-level acyclic (monotone generations pass), but grouping welds
//! {A, C} into one step that transitively needs its own output.

use typemigrate::{Eq, Grouped, IntoRows, Migrate, Table};

#[allow(dead_code)]
#[derive(Table)]
#[root]
#[table = "a"]
struct A {
    #[key]
    id: i64,
}

#[allow(dead_code)]
#[derive(Table)]
#[generation(after = A)]
#[table = "b"]
struct B {
    #[key]
    id: i64,
}

#[allow(dead_code)]
#[derive(Table)]
#[generation(after = B)]
#[table = "c"]
struct C {
    #[key]
    id: i64,
    a_id: i64,
}

#[allow(dead_code)]
#[derive(Table)]
#[generation(4)]
#[table = "d"]
struct D {
    #[key]
    id: i64,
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
