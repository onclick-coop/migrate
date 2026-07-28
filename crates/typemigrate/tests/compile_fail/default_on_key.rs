//! #[default] on a #[key] field is rejected until identity/sequence support
//! lands: the shadow-table swap would need to resync sequences, or the
//! app's next insert collides with preserved ids.

use typemigrate::Table;

#[derive(Table)]
#[table = "things"]
struct Thing {
    #[key]
    #[default(raw = "nextval('things_id_seq')")]
    id: i64,
}
impl typemigrate::Generation for Thing {
    type After = typemigrate::Root;
    const VALUE: u32 = 1;
}

fn main() {}
