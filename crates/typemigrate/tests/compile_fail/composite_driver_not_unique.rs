//! A composite driver must be the declared #[key] (or #[unique]) — an
//! arbitrary column pair carries no Unique evidence, exactly like a
//! non-unique single driver. Note org_id IS part of the key: being a key
//! COMPONENT grants no per-column uniqueness.

use typemigrate::{Eq, Grouped, IntoRows, Migrate, Table};

#[derive(Table)]
#[table = "members"]
struct MemberV1 {
    #[key]
    org_id: i64,
    #[key]
    user_id: i64,
    role: String,
}
impl typemigrate::Generation for MemberV1 {
    type After = typemigrate::Root;
}

#[derive(Table)]
#[table = "visits"]
struct Visit {
    #[key]
    id: i64,
    org_id: i64,
    role: String,
}
impl typemigrate::Generation for Visit {
    type After = typemigrate::Root;
}

#[derive(Table)]
#[table = "members"]
struct MemberV2 {
    #[key]
    org_id: i64,
    #[key]
    user_id: i64,
    visit_count: i64,
}
impl typemigrate::Generation for MemberV2 {
    type After = MemberV1;
}

impl Migrate for MemberV2 {
    type From = Grouped<MemberV1, Visit>;
    // (org_id, role) is not the key tuple: no Unique evidence.
    type On = Eq<(member_v1::org_id, member_v1::role), (visit::org_id, visit::role)>;
    fn migrate(_: Grouped<MemberV1, Visit>) -> impl IntoRows<Self> {
        Vec::<MemberV2>::new()
    }
}

fn main() {}
