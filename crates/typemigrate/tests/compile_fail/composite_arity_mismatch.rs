//! A composite driver joined against a single child column: the ColumnSet
//! SqlType equality ((i64, i64) vs i64) rejects the arity mismatch.

use typemigrate::{Eq, Grouped, IntoRows, Migrate, Table};

#[derive(Table)]
#[root]
#[table = "members"]
struct MemberV1 {
    #[key]
    org_id: i64,
    #[key]
    user_id: i64,
}

#[derive(Table)]
#[root]
#[table = "visits"]
struct Visit {
    #[key]
    id: i64,
    org_id: i64,
}

#[derive(Table)]
#[generation(after = MemberV1)]
#[table = "members"]
struct MemberV2 {
    #[key]
    org_id: i64,
    #[key]
    user_id: i64,
    visit_count: i64,
}

impl Migrate for MemberV2 {
    type From = Grouped<MemberV1, Visit>;
    type On = Eq<(member_v1::org_id, member_v1::user_id), visit::org_id>;
    fn migrate(_: Grouped<MemberV1, Visit>) -> impl IntoRows<Self> {
        Vec::<MemberV2>::new()
    }
}

fn main() {}
