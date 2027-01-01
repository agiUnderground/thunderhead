//! Small serde helpers so the X11 JSON payloads match the Go structures
//! exactly (Go marshals an empty nil slice as `null` and omits zero fields).

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Serialize an empty vector as `null` (a Go nil slice).
pub(crate) fn serialize_null_if_empty<T: Serialize, S: Serializer>(
    items: &[T],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if items.is_empty() { serializer.serialize_none() } else { items.serialize(serializer) }
}

/// Deserialize `null` as an empty vector.
pub(crate) fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

/// True when the boolean is false (for `skip_serializing_if`).
pub(crate) fn is_false(v: &bool) -> bool {
    !*v
}

/// True when the integer is zero (for `skip_serializing_if`).
pub(crate) fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

/// True when the integer is zero (for `skip_serializing_if`).
pub(crate) fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

/// True when the float is zero (for `skip_serializing_if`).
pub(crate) fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}
