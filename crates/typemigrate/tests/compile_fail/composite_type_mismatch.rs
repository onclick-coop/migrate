//! Composite join sides must agree positionwise: (i64, String) against
//! (String, i64) — same columns, wrong order — is rejected.

use typemigrate::{Eq, Grouped, IntoRows, Migrate, Table};

#[derive(Table)]
#[root]
#[table = "members"]
struct MemberV1 {
    #[key]
    org_id: i64,
    #[key]
    region: String,
}

#[derive(Table)]
#[root]
#[table = "visits"]
struct Visit {
    #[key]
    id: i64,
    org_id: i64,
    region: String,
}

#[derive(Table)]
#[generation(after = MemberV1)]
#[table = "members"]
struct MemberV2 {
    #[key]
    org_id: i64,
    #[key]
    region: String,
    visit_count: i64,
}

impl Migrate for MemberV2 {
    type From = Grouped<MemberV1, Visit>;
    // Child side swapped: (region, org_id) against driver (org_id, region).
    type On = Eq<(member_v1::org_id, member_v1::region), (visit::region, visit::org_id)>;
    fn migrate(_: Grouped<MemberV1, Visit>) -> impl IntoRows<Self> {
        Vec::<MemberV2>::new()
    }
}

fn main() {}
