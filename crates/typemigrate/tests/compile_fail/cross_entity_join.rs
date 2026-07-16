//! Ids are typed by entity: joining a Countries id against a Venues id must
//! not compile, even though both are BIGINT on the wire — Eq's SqlType
//! equality bound now carries entity identity.

use typemigrate::{Entity, Eq, Grouped, Id, IntoRows, Migrate, Table};

struct Countries;
impl Entity for Countries {
    type Raw = i64;
}
struct Venues;
impl Entity for Venues {
    type Raw = i64;
}

#[derive(Table)]
#[generation(1)]
#[table = "countries"]
struct Country {
    #[key]
    id: Id<Countries>,
}

#[derive(Table)]
#[generation(1)]
#[table = "events"]
struct Event {
    #[key]
    id: i64,
    venue_id: Id<Venues>,
}

#[derive(Table)]
#[generation(1)]
#[table = "summaries"]
struct Summary {
    #[key]
    id: i64,
}

impl Migrate for Summary {
    type From = Grouped<Country, Event>;
    // Id<Countries> vs Id<Venues>: same wire type, different entities.
    type On = Eq<country::id, event::venue_id>;
    fn migrate(_group: Grouped<Country, Event>) -> impl IntoRows<Self> {
        None::<Summary>
    }
}

fn main() {}
