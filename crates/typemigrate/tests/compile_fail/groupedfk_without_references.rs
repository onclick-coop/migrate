//! GroupedFk requires the child column to carry References evidence — a
//! plain column (no #[references], no FOREIGN KEY) cannot claim orphans are
//! impossible.

use typemigrate::{Eq, GroupedFk, IntoRows, Migrate, Table};

#[derive(Table)]
#[table = "parents"]
struct Parent {
    #[key]
    id: i64,
}
impl typemigrate::Generation for Parent {
    type After = typemigrate::Root;
    const VALUE: u32 = 1;
}

#[derive(Table)]
#[table = "children"]
struct Child {
    #[key]
    id: i64,
    parent_id: i64, // no #[references(Parent)]
}
impl typemigrate::Generation for Child {
    type After = typemigrate::Root;
    const VALUE: u32 = 1;
}

#[derive(Table)]
#[table = "parents"]
struct ParentV2 {
    #[key]
    id: i64,
}
impl typemigrate::Generation for ParentV2 {
    type After = typemigrate::Root;
    const VALUE: u32 = 2;
}

impl Migrate for ParentV2 {
    type From = GroupedFk<Parent, Child>;
    type On = Eq<parent::id, child::parent_id>;
    fn migrate(GroupedFk(parent, _children): GroupedFk<Parent, Child>) -> impl IntoRows<Self> {
        ParentV2 { id: parent.id }
    }
}

fn main() {}
