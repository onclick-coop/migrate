//! Smoke test for `#[derive(Table)]`: the emitted impls must match what the
//! hand-written impls in worked_example.rs look like.

use typemigrate::{Column, Entity, Id, SqlKind, Source, Table};

struct Countries;
impl Entity for Countries {
    type Raw = i64;
}

#[allow(dead_code)] // fields are only reflected via schema(), never read
#[derive(Table)]
#[table = "countries"]
struct Country {
    #[key]
    id: Id<Countries>,
    name: String,
    motto: Option<String>,
}

#[allow(dead_code)] // fields are only reflected via schema(), never read
#[derive(Table)]
#[table = "countries"]
#[version(id = "country_v2")]
struct CountryV2 {
    #[key]
    id: Id<Countries>,
    name: String,
}

#[test]
fn derive_emits_table_impl() {
    assert_eq!(Country::NAME, "countries");
    assert_eq!(Country::VERSION_ID, "Country");

    let schema = Country::schema();
    assert_eq!(schema.table, "countries");
    assert_eq!(schema.columns.len(), 3);

    assert_eq!(schema.columns[0].name, "id");
    assert_eq!(schema.columns[0].kind, SqlKind::BigInt);
    assert!(schema.columns[0].primary_key);
    assert!(!schema.columns[0].nullable);

    assert_eq!(schema.columns[2].name, "motto");
    assert_eq!(schema.columns[2].kind, SqlKind::Text);
    assert!(schema.columns[2].nullable);
}

#[test]
fn derive_respects_version_id_override() {
    assert_eq!(CountryV2::VERSION_ID, "country_v2");
    assert_eq!(CountryV2::NAME, "countries");
}

#[test]
fn derive_emits_source_impl() {
    let tables = <Country as Source>::tables();
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].table, "countries");
    assert_eq!(tables[0].version, "Country");
}

#[test]
fn derive_emits_column_markers() {
    assert_eq!(<country::id as Column>::NAME, "id");
    assert_eq!(<country::motto as Column>::NAME, "motto");
    assert_eq!(<country_v2::name as Column>::NAME, "name");
}

#[test]
fn derive_marks_key_columns_unique() {
    fn assert_unique<C: typemigrate::Unique>() {}
    assert_unique::<country::id>();
    assert_unique::<country_v2::id>();
    // (country::name has no marker — using it as a join driver would be a
    // compile error, which is the point; pinning that needs trybuild.)
}

#[test]
fn derive_emits_keyed_impl() {
    use typemigrate::Keyed;
    // The designated key is typed: Key names the marker, key() reads the row.
    assert_eq!(<<Country as Keyed>::Key as Column>::NAME, "id");
    let row = Country { id: Id(42), name: "Erewhon".into(), motto: None };
    assert_eq!(row.key(), &Id(42));
}

#[test]
fn typed_id_keeps_its_wire_representation() {
    // Id<Countries> is a distinct type, but the DDL sees the raw kind.
    assert_eq!(Country::schema().columns[0].kind, SqlKind::BigInt);
}
