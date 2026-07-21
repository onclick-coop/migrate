//! Version-independent entity identity.
//!
//! A row's identity outlives the version structs that carry it — that's the
//! premise of migrating rows — so ids must not be typed by version
//! (`Id<UserV3>` would force a version bump through every referencing table
//! whenever users move to V4). An [`Entity`] is a zero-sized marker for the
//! version-independent thing (`struct Users;`), and [`Id<Users>`] is its id
//! type, identical across every version struct.
//!
//! Deliberately orthogonal to `#[table = "..."]` naming: what an entity *is*
//! and where it physically *lives* stay separable (a rename or name swap is
//! not an identity change). Whether to unify them later is an open question.
//!
//! Changing an entity's raw id type (e.g. `i64` -> UUID) is a real migration
//! `Id` cannot express — historical version structs must keep compiling for
//! fresh-DB replay. The escape hatch: `Id` is opt-in sugar, so transition
//! versions declare the column as the raw type directly.

use std::cmp::Ordering;
use std::error::Error;
use std::fmt;
use std::hash::{Hash, Hasher};

use bytes::BytesMut;
use postgres::types::{FromSql, IsNull, ToSql, Type};

use crate::table::{AsSqlKind, SqlKind};

/// Marker for a version-independent entity (`struct Users;`). `Raw` is the
/// wire type of its ids — declared once per entity, so every column holding
/// this entity's id agrees on representation by construction.
pub trait Entity: 'static {
    type Raw;
}

/// A typed id: `Id<Users>` and `Id<Countries>` are different types even when
/// both are `BIGINT` on the wire, so joining or assigning across entities is
/// a compile error — `Eq`'s existing `SqlType` equality bound does the
/// enforcement, no extra machinery.
///
/// How raw values are *generated* (sequence vs UUID) stays the developer's
/// business; this is only the wrapper. (Future hook: a deterministic
/// `Id::derive(parent, idx)` for fan-out rows would keep migrate bodies
/// pure-function testable, where UUIDv7's timestamp+randomness would not.)
pub struct Id<E: Entity>(pub E::Raw);

impl<E: Entity> fmt::Debug for Id<E>
where
    E::Raw: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Id").field(&self.0).finish()
    }
}

impl<E: Entity> Clone for Id<E>
where
    E::Raw: Clone,
{
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<E: Entity> Copy for Id<E> where E::Raw: Copy {}

impl<E: Entity> PartialEq for Id<E>
where
    E::Raw: PartialEq,
{
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<E: Entity> Eq for Id<E> where E::Raw: Eq {}

impl<E: Entity> PartialOrd for Id<E>
where
    E::Raw: PartialOrd,
{
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        self.0.partial_cmp(&other.0)
    }
}

impl<E: Entity> Ord for Id<E>
where
    E::Raw: Ord,
{
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}

impl<E: Entity> Hash for Id<E>
where
    E::Raw: Hash,
{
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl<E: Entity> crate::column::NonNull for Id<E> where E::Raw: crate::column::NonNull {}

/// SQLite wire impls — the per-backend twin of the postgres pair above.
impl<E: Entity> rusqlite::types::FromSql for Id<E>
where
    E::Raw: rusqlite::types::FromSql,
{
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        E::Raw::column_result(value).map(Id)
    }
}

impl<E: Entity> rusqlite::types::ToSql for Id<E>
where
    E::Raw: rusqlite::types::ToSql,
{
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        self.0.to_sql()
    }
}

impl<E: Entity> AsSqlKind for Id<E>
where
    E::Raw: AsSqlKind,
{
    const KIND: SqlKind = <E::Raw as AsSqlKind>::KIND;
}

impl<'a, E: Entity> FromSql<'a> for Id<E>
where
    E::Raw: FromSql<'a>,
{
    fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn Error + Sync + Send>> {
        E::Raw::from_sql(ty, raw).map(Self)
    }
    fn accepts(ty: &Type) -> bool {
        E::Raw::accepts(ty)
    }
}

impl<E: Entity> ToSql for Id<E>
where
    E::Raw: ToSql,
{
    fn to_sql(
        &self,
        ty: &Type,
        out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        self.0.to_sql(ty, out)
    }
    fn accepts(ty: &Type) -> bool {
        E::Raw::accepts(ty)
    }
    fn to_sql_checked(
        &self,
        ty: &Type,
        out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        self.0.to_sql_checked(ty, out)
    }
}
