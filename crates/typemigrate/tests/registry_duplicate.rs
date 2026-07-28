//! Duplicate producers ARE expressible through the trait path: coherence
//! guards types, but the graph's identity is the VERSION_ID *string* (the
//! struct name by default). Two modules each declaring a `SettingsV1` are
//! different types with one identity — the producer-uniqueness rule catches
//! it at graph construction. (Own test binary: isolated inventory registry.)

use typemigrate::{GraphError, MigrationGraph};

mod billing {
    use typemigrate::{Entity, Id, IntoRows, Migrate, Table, migration};

    pub struct Settings;
    impl Entity for Settings {
        type Raw = i64;
    }

    #[allow(dead_code)]
    #[derive(Table)]
    #[table = "billing_settings"]
    pub struct SettingsV0 {
        #[key]
        id: Id<Settings>,
    }
    impl typemigrate::Generation for SettingsV0 {
        type After = typemigrate::Root;
    }

    #[allow(dead_code)]
    #[derive(Table)]
    #[table = "billing_settings"]
    pub struct SettingsV1 {
        #[key]
        id: Id<Settings>,
        currency: String,
    }

    #[migration]
    impl Migrate for SettingsV1 {
        type From = SettingsV0;
        type On = ();
        fn migrate(row: SettingsV0) -> impl IntoRows<Self> {
            SettingsV1 {
                id: row.id,
                currency: "USD".into(),
            }
        }
    }
}

mod notifications {
    use typemigrate::{Entity, Id, IntoRows, Migrate, Table, migration};

    pub struct Settings;
    impl Entity for Settings {
        type Raw = i64;
    }

    #[allow(dead_code)]
    #[derive(Table)]
    #[table = "notification_settings"]
    pub struct SettingsV0 {
        #[key]
        id: Id<Settings>,
    }
    impl typemigrate::Generation for SettingsV0 {
        type After = typemigrate::Root;
    }

    // Same struct name as billing's — a different TYPE, but the same
    // default VERSION_ID string. #[version(id = "...")] is the fix.
    #[allow(dead_code)]
    #[derive(Table)]
    #[table = "notification_settings"]
    pub struct SettingsV1 {
        #[key]
        id: Id<Settings>,
        email_enabled: bool,
    }

    #[migration]
    impl Migrate for SettingsV1 {
        type From = SettingsV0;
        type On = ();
        fn migrate(row: SettingsV0) -> impl IntoRows<Self> {
            SettingsV1 {
                id: row.id,
                email_enabled: true,
            }
        }
    }
}

#[test]
fn version_id_collisions_across_types_are_rejected() {
    // Both impls compiled and registered fine — coherence can't see this.
    // The graph can: same version id, two producers. (The SettingsV0 roots
    // collide too; producer uniqueness fires first on the targets.)
    let err = MigrationGraph::from_registry().unwrap_err();
    assert!(
        matches!(
            err,
            GraphError::DuplicateProducer {
                version: "SettingsV1",
                ..
            }
        ),
        "{err}"
    );

    // The diagnostic names both culprit types by full path and the fix.
    let message = err.to_string();
    assert!(message.contains("billing::SettingsV1"), "{message}");
    assert!(message.contains("notifications::SettingsV1"), "{message}");
    assert!(message.contains("#[version(id = "), "{message}");
}
