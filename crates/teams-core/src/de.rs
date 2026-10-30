//! Serde helpers for Teams JSON, which sends explicit `null` for "empty" fields.

use serde::{Deserialize, Deserializer};

/// Treats `null` like a missing field: `T::default()`.
pub fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}
