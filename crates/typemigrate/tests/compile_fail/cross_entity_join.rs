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
#[table = "countries"]
struct Country {
    #[key]
    id: Id<Countries>,
}
impl typemigrate::Generation for Country {
    type After = typemigrate::Root;
    const VALUE: u32 = 1;
}

#[derive(Table)]
#[table = "events"]
struct Event {
    #[key]
    id: i64,
    venue_id: Id<Venues>,
}
impl typemigrate::Generation for Event {
    type After = typemigrate::Root;
    const VALUE: u32 = 1;
}

#[derive(Table)]
#[table = "summaries"]
struct Summary {
    #[key]
    id: i64,
}
impl typemigrate::Generation for Summary {
    type After = typemigrate::Root;
    const VALUE: u32 = 1;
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
