//! GroupedFk requires the child column to carry References evidence — a
//! plain column (no #[references], no FOREIGN KEY) cannot claim orphans are
//! impossible.

use typemigrate::{Eq, GroupedFk, IntoRows, Migrate, Table};

#[derive(Table)]
#[generation(1)]
#[table = "parents"]
struct Parent {
    #[key]
    id: i64,
}

#[derive(Table)]
#[generation(1)]
#[table = "children"]
struct Child {
    #[key]
    id: i64,
    parent_id: i64, // no #[references(Parent)]
}

#[derive(Table)]
#[generation(2)]
#[table = "parents"]
struct ParentV2 {
    #[key]
    id: i64,
}

impl Migrate for ParentV2 {
    type From = GroupedFk<Parent, Child>;
    type On = Eq<parent::id, child::parent_id>;
    fn migrate(GroupedFk(parent, _children): GroupedFk<Parent, Child>) -> impl IntoRows<Self> {
        ParentV2 { id: parent.id }
    }
}

fn main() {}
