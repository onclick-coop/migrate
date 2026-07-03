//! Smoke test for `#[derive(Table)]`: the emitted impls must match what the
//! hand-written impls in worked_example.rs look like.

use typemigrate::{Column, SqlKind, Source, Table};

#[allow(dead_code)] // fields are only reflected via schema(), never read
#[derive(Table)]
#[table = "countries"]
struct Country {
    #[key]
    id: i64,
    name: String,
    motto: Option<String>,
}

#[allow(dead_code)] // fields are only reflected via schema(), never read
#[derive(Table)]
#[table = "countries"]
#[version(id = "country_v2")]
struct CountryV2 {
    #[key]
    id: i64,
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
