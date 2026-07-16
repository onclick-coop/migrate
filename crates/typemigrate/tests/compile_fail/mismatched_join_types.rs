//! Joining columns of different Rust types must be rejected: Eq bounds both
//! sides to the same SqlType (the original type-safety claim of the join
//! design).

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
    // i64 driver against a String child column: must not compile.
    type On = Eq<country::id, event::country_name>;
    fn migrate(_group: Grouped<Country, Event>) -> impl IntoRows<Self> {
        None::<Summary>
    }
}

fn main() {}
