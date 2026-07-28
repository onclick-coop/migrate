//! Smoke test for `#[derive(Table)]`: the emitted impls must match what the
//! hand-written impls in worked_example.rs look like.

use typemigrate::{Column, Entity, Id, Source, SqlKind, Table};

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
impl typemigrate::Generation for Country {
    type After = typemigrate::Root;
    const VALUE: u32 = 1;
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
impl typemigrate::Generation for CountryV2 {
    type After = Country;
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
fn derive_sources_generation_from_attribute_forms() {
    assert_eq!(
        Country::GENERATION,
        1,
        "After = Root grounds at the sentinel"
    );
    assert_eq!(CountryV2::GENERATION, 2, "After = Country: predecessor + 1");
    assert_eq!(<Country as Source>::MIN_GENERATION, 1);
    assert_eq!(<Country as Source>::MAX_GENERATION, 1);
}

// The #[generation(..)] attribute is sugar: a hand-written Generation impl
// satisfies the derive's projection identically.
#[allow(dead_code)]
#[derive(Table)]
#[table = "hand_rolled"]
struct HandRolled {
    #[key]
    id: i64,
}
impl typemigrate::Generation for HandRolled {
    // Naming the true predecessor while overriding the ordinal: the
    // adoption-gap escape hatch.
    type After = typemigrate::Root;
    const VALUE: u32 = 7;
}

#[test]
fn generation_impl_can_be_hand_written() {
    assert_eq!(HandRolled::GENERATION, 7);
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
    // The designated key is typed: Key names the marker (type-level only —
    // fn key() was removed when composite keys made "a reference to the key
    // value" unrepresentable for tuples the struct doesn't store).
    assert_eq!(<<Country as Keyed>::Key as Column>::NAME, "id");
    fn assert_key<T: typemigrate::Keyed<Key = K>, K>() {}
    assert_key::<Country, country::id>();
}

mod nested {
    use typemigrate::Table;

    // pub(super): the marker module must land one visibility level up
    // (pub(in super::super)) or the Keyed impl leaks — found by the
    // playground's frontier-gateway experiment.
    #[allow(dead_code)]
    #[derive(Table)]
    #[table = "things"]
    pub(super) struct ThingV1 {
        #[key]
        pub(super) id: i64,
    }
    impl typemigrate::Generation for ThingV1 {
        type After = typemigrate::Root;
    }
}

#[test]
fn derive_handles_pub_super_structs() {
    use typemigrate::Keyed;
    assert_eq!(<<nested::ThingV1 as Keyed>::Key as Column>::NAME, "id");
}

#[test]
fn root_tables_are_generation_one_automatically() {
    assert_eq!(
        nested::ThingV1::GENERATION,
        1,
        "After = Root implies generation 1"
    );
}

// The three per-column attributes: one token each emits DDL + evidence.
#[allow(dead_code)]
#[derive(Table)]
#[table = "cities"]
struct City {
    #[key]
    id: i64,
    #[unique]
    slug: String,
    #[default("temperate")]
    climate: String,
    #[references(Country)]
    country_id: Id<Countries>,
}
impl typemigrate::Generation for City {
    type After = typemigrate::Root;
    const VALUE: u32 = 1;
}

#[test]
fn per_column_attributes_emit_ddl_and_evidence() {
    let schema = City::schema();
    assert!(schema.columns[1].unique);
    assert_eq!(
        schema.columns[2].default,
        Some(typemigrate::ColumnDefault::Value(
            typemigrate::SqlValue::Text("temperate")
        ))
    );
    assert_eq!(schema.columns[3].references, Some(("countries", "id")));

    let ddl = schema.create_sql(None);
    assert!(ddl.contains("\"slug\" TEXT NOT NULL UNIQUE"), "{ddl}");
    assert!(ddl.contains("DEFAULT 'temperate'"), "{ddl}");
    assert!(ddl.contains("REFERENCES \"countries\"(\"id\")"), "{ddl}");

    // #[unique] emits the same join-driver evidence #[key] does...
    fn assert_unique<C: typemigrate::Unique>() {}
    assert_unique::<city::slug>();
    // ...and #[references] emits the GroupedFk evidence.
    fn assert_refs<C: typemigrate::References<Country>>() {}
    assert_refs::<city::country_id>();
}

#[test]
fn typed_id_keeps_its_wire_representation() {
    // Id<Countries> is a distinct type, but the DDL sees the raw kind.
    assert_eq!(Country::schema().columns[0].kind, SqlKind::BigInt);
}

#[test]
fn fan_in_after_pairs_take_max_and_nest() {
    use typemigrate::Generation;
    // Country: 1 (root), CountryV2: 2, HandRolled: 7 (overridden ordinal).
    struct FanIn;
    impl Generation for FanIn {
        type After = (CountryV2, HandRolled);
    }
    assert_eq!(<FanIn as Generation>::VALUE, 8, "max(2, 7) + 1");

    // Pairs nest: any fan-in width through one binary rule.
    struct Nested;
    impl Generation for Nested {
        type After = ((Country, HandRolled), CountryV2);
    }
    assert_eq!(<Nested as Generation>::VALUE, 8, "max(max(1, 7), 2) + 1");
}
