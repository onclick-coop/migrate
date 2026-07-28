//! A #[root] table cannot be the target of a forward migration: roots are by
//! definition not born from migrations. The Origin marker makes the two
//! states mutually exclusive (`Migrate: Table<Origin = Produced>`).

use typemigrate::{IntoRows, Migrate, Table, migration};

#[allow(dead_code)]
#[derive(Table)]
#[table = "sources"]
struct SourceV1 {
    #[key]
    id: i64,
}
impl typemigrate::Generation for SourceV1 {
    type After = typemigrate::Root;
    const VALUE: u32 = 1;
}

#[allow(dead_code)]
#[derive(Table)]
#[table = "targets"]
struct TargetV1 {
    #[key]
    id: i64,
}
impl typemigrate::Generation for TargetV1 {
    type After = typemigrate::Root;
}

#[migration]
impl Migrate for TargetV1 {
    type From = SourceV1;
    type On = ();
    fn migrate(row: SourceV1) -> impl IntoRows<Self> {
        TargetV1 { id: row.id }
    }
}

fn main() {}
