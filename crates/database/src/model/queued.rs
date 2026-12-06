//! The ways a queued job or event may hold models: one model, an `Option` of one, or a `Vec` of
//! them.
//!
//! The queue stores each model as its key and reads the row again when the job runs. The queue
//! crate builds above the model crate, so it handles the three shapes through [`__Models`].

use std::collections::HashMap;

use serde::de::{DeserializeOwned, Error as _};
use serde::ser::SerializeStruct as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::Model;
use crate::Result;

/// The stored form of one queued model: its key, and the connection the queue reads its row from
/// again.
///
/// A model read from the connection that its queries run on by default is stored as its bare key,
/// such as `42`. A model read from another connection, such as one a query named with
/// `connection`, or a scoped default from `db::using_connection`, is stored as
/// `{"key": 42, "connection": "tenant"}`, so the worker reads the same row back.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct __QueuedKey<K> {
    /// The model's key.
    pub key: K,
    /// The connection to read the row from, or `None` for the connection the model's queries run
    /// on by default.
    pub connection: Option<String>,
}

impl<K: Clone> __QueuedKey<K> {
    /// Returns the stored form of `model`.
    pub fn of<M: Model<Key = K>>(model: &M) -> Self {
        let default = M::META.connection.map_or_else(
            || crate::db::manager().configured_default_connection_name(),
            str::to_owned,
        );
        let connection = model
            .__connection()
            .name()
            .filter(|name| *name != default)
            .map(str::to_owned);

        Self {
            key: M::META.key.get(model).clone(),
            connection,
        }
    }
}

impl<K: Serialize> Serialize for __QueuedKey<K> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let Some(connection) = &self.connection else {
            return self.key.serialize(serializer);
        };
        let mut stored = serializer.serialize_struct("QueuedKey", 2)?;
        stored.serialize_field("key", &self.key)?;
        stored.serialize_field("connection", connection)?;
        stored.end()
    }
}

impl<'de, K: DeserializeOwned> Deserialize<'de> for __QueuedKey<K> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let stored = serde_json::Value::deserialize(deserializer)?;
        if let serde_json::Value::Object(fields) = &stored
            && let Some(connection) = fields.get("connection")
            && fields.len() == 2
            && let Some(key) = fields.get("key")
        {
            let connection = connection
                .as_str()
                .ok_or_else(|| D::Error::custom("`connection` must be a string"))?;
            return Ok(Self {
                key: K::deserialize(key).map_err(D::Error::custom)?,
                connection: Some(connection.to_owned()),
            });
        }

        Ok(Self {
            key: K::deserialize(stored).map_err(D::Error::custom)?,
            connection: None,
        })
    }
}

type Found<M> = HashMap<__QueuedKey<<M as Model>::Key>, M>;

/// A field of a queued job or event that holds models of one type.
#[expect(private_bounds, reason = "sealed: only the three shapes below hold models")]
pub trait __Models: Sized + Sealed + 'static {
    /// The type of model the field holds.
    type Model: Model;

    /// The keys of the field's models, in the form the queue stores them.
    type Keys: DeserializeOwned + Send + 'static;

    /// Whether restoring the field fails when a model's row no longer exists. A `Vec` leaves the
    /// missing model out instead.
    const REQUIRED: bool;

    /// Whether a payload without the field restores it as `None`.
    const OPTIONAL: bool;

    /// Returns the models the field holds.
    fn models(&self) -> impl Iterator<Item = &Self::Model>;

    /// Returns the field's stored form, built from the stored form of each model's key.
    ///
    /// # Errors
    ///
    /// Returns the error from `key` when `key` fails for one of the models.
    fn store(&self, key: impl FnMut(&Self::Model) -> Result<serde_json::Value>) -> Result<serde_json::Value>;

    /// Returns the keys whose rows the queue reads to restore the field.
    fn keys(keys: &Self::Keys) -> Vec<__QueuedKey<<Self::Model as Model>::Key>>;

    /// Rebuilds the field from its stored keys and the rows the queue found for them.
    fn restore(keys: Self::Keys, found: &Found<Self::Model>) -> Self;
}

trait Sealed {}

impl<M: Model> Sealed for M {}
impl<M: Model> Sealed for Option<M> {}
impl<M: Model> Sealed for Vec<M> {}

fn found<M: Model>(key: &__QueuedKey<M::Key>, found: &Found<M>) -> M {
    found
        .get(key)
        .cloned()
        .expect("the rows hold every key a model field decoded")
}

impl<M: Model> __Models for M {
    type Model = M;
    type Keys = __QueuedKey<M::Key>;

    const REQUIRED: bool = true;
    const OPTIONAL: bool = false;

    fn models(&self) -> impl Iterator<Item = &M> {
        std::iter::once(self)
    }

    fn store(&self, mut key: impl FnMut(&M) -> Result<serde_json::Value>) -> Result<serde_json::Value> {
        key(self)
    }

    fn keys(key: &__QueuedKey<M::Key>) -> Vec<__QueuedKey<M::Key>> {
        vec![key.clone()]
    }

    fn restore(key: __QueuedKey<M::Key>, rows: &Found<M>) -> Self {
        found(&key, rows)
    }
}

impl<M: Model> __Models for Option<M> {
    type Model = M;
    type Keys = Option<__QueuedKey<M::Key>>;

    const REQUIRED: bool = true;
    const OPTIONAL: bool = true;

    fn models(&self) -> impl Iterator<Item = &M> {
        self.iter()
    }

    fn store(&self, mut key: impl FnMut(&M) -> Result<serde_json::Value>) -> Result<serde_json::Value> {
        self.as_ref().map_or(Ok(serde_json::Value::Null), &mut key)
    }

    fn keys(key: &Option<__QueuedKey<M::Key>>) -> Vec<__QueuedKey<M::Key>> {
        key.iter().cloned().collect()
    }

    fn restore(key: Option<__QueuedKey<M::Key>>, rows: &Found<M>) -> Self {
        key.map(|key| found(&key, rows))
    }
}

impl<M: Model> __Models for Vec<M> {
    type Model = M;
    type Keys = Vec<__QueuedKey<M::Key>>;

    const REQUIRED: bool = false;
    const OPTIONAL: bool = false;

    fn models(&self) -> impl Iterator<Item = &M> {
        self.iter()
    }

    fn store(&self, key: impl FnMut(&M) -> Result<serde_json::Value>) -> Result<serde_json::Value> {
        self.iter()
            .map(key)
            .collect::<Result<_>>()
            .map(serde_json::Value::Array)
    }

    fn keys(keys: &Vec<__QueuedKey<M::Key>>) -> Vec<__QueuedKey<M::Key>> {
        keys.clone()
    }

    fn restore(keys: Vec<__QueuedKey<M::Key>>, rows: &Found<M>) -> Self {
        keys.iter().filter_map(|key| rows.get(key).cloned()).collect()
    }
}
