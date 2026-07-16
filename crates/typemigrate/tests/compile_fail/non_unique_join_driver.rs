//! Joining on a non-unique driver column must be rejected: duplicate driver
//! keys make group semantics ambiguous, so Eq requires the driver side to
//! carry Unique evidence (a #[key] field).

use typemigrate::{Eq, Grouped, IntoRows, Migrate, Table};

#[derive(Table)]
#[generation(1)]
#[table = "countries"]
struct Country {
    #[key]
    id: i64,
    name: String,
}

#[derive(Table)]
#[generation(1)]
#[table = "events"]
struct Event {
    #[key]
    id: i64,
    country_name: String,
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
    // `country::name` is not #[key]: no Unique evidence, must not compile.
    type On = Eq<country::name, event::country_name>;
    fn migrate(_group: Grouped<Country, Event>) -> impl IntoRows<Self> {
        None::<Summary>
    }
}

fn main() {}
