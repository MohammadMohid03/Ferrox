//! Extractors that report bad input as structured 400 errors (axum's own
//! rejections are plain text).

use axum::extract::{FromRequestParts, Path, Query};
use axum::http::request::Parts;
use serde::de::DeserializeOwned;

use crate::error::ApiError;

/// Query string, deserialized into `T`.
#[derive(Debug)]
pub struct ApiQuery<T>(pub T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequestParts<S> for ApiQuery<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Query::<T>::from_request_parts(parts, state)
            .await
            .map(|Query(v)| Self(v))
            .map_err(|e| ApiError::bad_request(e.body_text()))
    }
}

/// Path parameters, deserialized into `T`.
#[derive(Debug)]
pub struct ApiPath<T>(pub T);

impl<T: DeserializeOwned + Send, S: Send + Sync> FromRequestParts<S> for ApiPath<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Path::<T>::from_request_parts(parts, state)
            .await
            .map(|Path(v)| Self(v))
            .map_err(|e| ApiError::bad_request(e.body_text()))
    }
}

/// Validates a base58 Solana address (32 bytes).
pub fn address(value: &str, what: &str) -> Result<String, ApiError> {
    match bs58::decode(value).into_vec() {
        Ok(bytes) if bytes.len() == 32 => Ok(value.to_string()),
        _ => Err(ApiError::bad_request(format!(
            "{what} is not a valid address"
        ))),
    }
}

/// Checks `value` is within `min..=max`.
pub fn bounded(value: u32, min: u32, max: u32, what: &str) -> Result<i64, ApiError> {
    if (min..=max).contains(&value) {
        Ok(i64::from(value))
    } else {
        Err(ApiError::bad_request(format!(
            "{what} must be between {min} and {max}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_addresses() {
        assert!(address("11111111111111111111111111111111", "x").is_ok());
        assert!(address("859smdS7G9dyi9vPuwBVJTZQnAij4tB5cPZko9RabHu5", "x").is_ok());
        assert!(address("short", "x").is_err());
        assert!(address("0OIl", "x").is_err()); // not base58
    }

    #[test]
    fn bounds() {
        assert_eq!(bounded(5, 1, 10, "limit").unwrap(), 5);
        assert!(bounded(0, 1, 10, "limit").is_err());
        assert!(bounded(11, 1, 10, "limit").is_err());
    }
}
