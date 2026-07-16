//! A version struct with no trailing digits and no #[generation(n)] cannot
//! silently default: the witness label must come from somewhere the
//! developer chose.

use typemigrate::Table;

#[derive(Table)]
#[table = "widgets"]
struct Widget {
    #[key]
    id: i64,
}

fn main() {}
