//! # Collection & Memory error types for Weil collections, WeilChain applets and runtime.
//!
//! This module defines strongly-typed error variants used by Weil collection
//! types (e.g., `WeilVec`) and memory/chunking utilities. Errors derive
//! [`thiserror::Error`] for ergonomic `Display` and `std::error::Error` support.
//!
//! This module exposes a single error enum, `WeilError`, with structured
//! context types (`MethodError`, `AppletCallError`). It is compatible with
//! `anyhow`, `thiserror`, and `serde` for transport across process boundaries.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Error returned when indexing beyond the bounds of a Weil collection
/// (e.g., accessing an element at `index` when `index >= len`).
#[derive(Debug, Error)]
#[error("index out of bound error: index {} accessed for length {}", self.index, self.len)]
pub struct IndexOutOfBoundsError {
    /// The index that was requested.
    pub index: usize,
    /// The collection length at the time of access.
    pub len: usize,
}

/// Error returned when a chunk's size does not match the expected size.
///
/// Typical for streaming or segmented I/O where each chunk must be of a fixed size.
#[derive(Debug, Error)]
#[error("chunk with invalid size received: expected with size {}, got {}", self.expected_size, self.received_size)]
pub struct InvalidChunkSizeError {
    /// Size (in bytes) that was expected for the chunk.
    pub expected_size: u32,
    /// Size (in bytes) actually received.
    pub received_size: u32,
}

/// Error returned when a `WeilMemory` chunk size is out of range.
///
/// In this runtime, a `WeilMemory` chunk must be between 1 byte and 64 KiB
/// (1 WASM page).
#[derive(Debug, Error)]
#[error("`WeilMemory` chunk size must be between 1 byte and 64 KiB (1 WASM page), got {}", self.received_size)]
pub struct ChunkSizeError {
    /// Size (in bytes) actually received for the chunk.
    pub received_size: u32,
}

/// Context for method-level errors (name + message).
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct MethodError {
    /// Name of the method where the error occurred.
    method_name: String,
    /// Human-readable error message.
    err_msg: String,
}

impl MethodError {
    /// Construct a new `MethodError`.
    pub fn new(method_name: String, err_msg: String) -> Self {
        MethodError {
            method_name,
            err_msg,
        }
    }
    /// Method name accessor.
    pub fn method_name(&self) -> &str {
        &self.method_name
    }
    /// Error message accessor.
    pub fn message(&self) -> &str {
        &self.err_msg
    }
}

/// Context for applet call errors (applet id + method + message).
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AppletCallError {
    /// Applet identifier (address / id string).
    #[serde(rename = "contract_id")]
    applet_id: String,
    /// Method invoked on the applet.
    method_name: String,
    /// Human-readable error message.
    err_msg: String,
}

impl AppletCallError {
    /// Applet id accessor.
    pub fn applet_id(&self) -> &str {
        &self.applet_id
    }
    /// Method name accessor.
    pub fn method_name(&self) -> &str {
        &self.method_name
    }
    /// Error message accessor.
    pub fn message(&self) -> &str {
        &self.err_msg
    }
}

/// Top-level error for the Weil platform.
///
/// Variants are designed to preserve enough context for logging and for
/// serialization over the wire. Messages are human-readable; if you need
/// programmatic matching, prefer matching on the enum variants.
///
/// The `serde` renames keep the names the WeilChain VM uses on the wire.
///
/// # Example
/// ```
/// use serde_json::json;
/// use wadk::errors::WeilError;
///
/// // Construct from a serde_json error:
/// let bad = serde_json::from_str::<serde_json::Value>("not-json").unwrap_err();
/// let err = WeilError::new_method_argument_deserialization_error("init".into(), bad);
/// assert!(matches!(err, WeilError::MethodArgumentDeserializationError(_)));
///
/// // Display is human-friendly:
/// let s = err.to_string();
/// assert!(s.contains("arguments for method `init` cannot be deserialized"));
/// ```
#[derive(Debug, Error, Serialize, Deserialize, Clone)]
#[non_exhaustive]
pub enum WeilError {
    /// The JSON arguments passed to an applet method could not be deserialized.
    #[error("arguments for method `{}` cannot be deserialized: {}", ._0.method_name, ._0.err_msg)]
    MethodArgumentDeserializationError(MethodError),

    /// An applet method returned an `Err`; carries the method name and its error message.
    #[error("method `{}` returned with an error: {}", ._0.method_name, ._0.err_msg)]
    FunctionReturnedWithError(MethodError),

    /// The WASM module trapped while executing an applet method.
    #[error("a trap occurred while executing method `{}`: {}", ._0.method_name, ._0.err_msg)]
    TrapOccurredWhileWasmModuleExecution(MethodError),

    /// The given key has no entry in the persisted collection state.
    #[error("key `{0}` not found in the collection state")]
    KeyNotFoundInCollection(String),

    /// Deleting the collection item with the given key returned no value.
    #[error("no value returned from deleting collection item with key `{0}`")]
    NoValueReturnedFromDeletingCollectionItem(String),

    /// No collection entries exist whose keys start with the given prefix.
    #[error("no entry found in collections for keys with prefix `{0}`")]
    EntriesNotFoundInCollectionForKeysWithPrefix(String),

    /// A cross-applet call reached the target applet, but its method failed.
    #[error("error occurred while executing applet method `{}` with id `{}`: {}", ._0.method_name, ._0.applet_id, ._0.err_msg)]
    #[serde(rename = "ContractMethodExecutionError")]
    AppletMethodExecutionError(AppletCallError),

    /// A cross-applet call to the given applet and method was invalid.
    #[error("invalid cross-applet call with id `{}` to method `{}`: {}", ._0.applet_id, ._0.method_name, ._0.err_msg)]
    #[serde(rename = "InvalidCrossContractCallError")]
    InvalidCrossAppletCallError(AppletCallError),

    /// The result of a cross-applet call could not be deserialized into the expected type.
    #[error("result from cross-applet call with id `{}` and method `{}` cannot be deserialized: {}", ._0.applet_id, ._0.method_name, ._0.err_msg)]
    #[serde(rename = "CrossContractCallResultDeserializationError")]
    CrossAppletCallResultDeserializationError(AppletCallError),

    /// An error reported by the LLM cluster.
    #[error("LLM cluster error occurred: {0}")]
    LLMClusterError(String),

    /// A streaming response could not be deserialized.
    #[error("streaming response cannot be deserialized: {0}")]
    StreamingResponseDeserializationError(String),

    /// Data received from the host was malformed (e.g. not valid UTF-8 or an undecodable error payload).
    #[error("invalid data received: {0}")]
    InvalidDataReceivedError(String),

    /// An outbound call (outcall) to an external service failed.
    #[error("error making an outcall: {0}")]
    OutcallError(String),

    /// The host reported a problem with the WASM module (e.g. size limit reached or missing `__new`/`__free` exports), or a host query result could not be decoded.
    #[error("invalid wasm module: {0}")]
    InvalidWasmModuleError(String),

    /// A WeilChain platform-level error.
    #[error("platform error: {0}")]
    PlatformError(String),

    /// An error occurred while reading or writing a byte stream.
    #[error("stream error: {0}")]
    ByteStreamError(String),

    /// Catch-all error with a free-form message (e.g. a value that could not be serialized to JSON).
    #[error("error occured while processing the request: {0}")]
    GenericError(String),
}

impl WeilError {
    /// Helper: wrap a `serde_json::Error` as a method argument deserialization error.
    pub fn new_method_argument_deserialization_error(
        method_name: String,
        serde_error: serde_json::Error,
    ) -> Self {
        Self::MethodArgumentDeserializationError(MethodError::new(
            method_name,
            serde_error.to_string(),
        ))
    }

    /// Creates a [`WeilError::ByteStreamError`] with the given message.
    pub fn new_byte_stream_error(msg: String) -> Self {
        Self::ByteStreamError(msg)
    }
    /// Creates a [`WeilError::PlatformError`] with the given message.
    pub fn new_platform_error(msg: String) -> Self {
        Self::PlatformError(msg)
    }
    /// Creates a [`WeilError::OutcallError`] with the given message.
    pub fn new_outcall_error(msg: String) -> Self {
        Self::OutcallError(msg)
    }
    /// Creates a [`WeilError::StreamingResponseDeserializationError`] with the given message.
    pub fn new_streaming_response_deserialization_error(msg: String) -> Self {
        Self::StreamingResponseDeserializationError(msg)
    }
    /// Creates a [`WeilError::LLMClusterError`] with the given message.
    pub fn new_llm_cluster_error(msg: String) -> Self {
        Self::LLMClusterError(msg)
    }
    /// Creates a [`WeilError::NoValueReturnedFromDeletingCollectionItem`] for the given key.
    pub fn new_no_value_returned_from_deleting_collection_item_error(key: String) -> Self {
        Self::NoValueReturnedFromDeletingCollectionItem(key)
    }
    /// Creates a [`WeilError::EntriesNotFoundInCollectionForKeysWithPrefix`] for the given key prefix.
    pub fn new_entries_not_found_in_collection_for_keys_with_prefix_error(prefix: String) -> Self {
        Self::EntriesNotFoundInCollectionForKeysWithPrefix(prefix)
    }
    /// Creates a [`WeilError::FunctionReturnedWithError`] from a method name and the error it returned.
    pub fn new_function_returned_with_error<T: ToString>(method_name: String, err: T) -> Self {
        Self::FunctionReturnedWithError(MethodError::new(method_name, err.to_string()))
    }
    /// Creates a [`WeilError::TrapOccurredWhileWasmModuleExecution`] from a method name and the trap error.
    pub fn new_trap_occurred_while_module_execution_error(
        method_name: String,
        err: anyhow::Error,
    ) -> Self {
        Self::TrapOccurredWhileWasmModuleExecution(MethodError::new(method_name, err.to_string()))
    }
    /// Creates a [`WeilError::KeyNotFoundInCollection`] for the given key.
    pub fn new_key_not_found_in_collection_error(key: String) -> Self {
        Self::KeyNotFoundInCollection(key)
    }
    /// Creates a [`WeilError::AppletMethodExecutionError`] from an applet id, method name and error.
    pub fn new_applet_method_execution_error<T: ToString>(
        applet_id: String,
        method_name: String,
        err: T,
    ) -> Self {
        Self::AppletMethodExecutionError(AppletCallError {
            applet_id,
            method_name,
            err_msg: err.to_string(),
        })
    }
    /// Creates a [`WeilError::InvalidCrossAppletCallError`] from an applet id, method name and message.
    pub fn new_invalid_cross_applet_call_error(
        applet_id: String,
        method_name: String,
        err: String,
    ) -> Self {
        Self::InvalidCrossAppletCallError(AppletCallError {
            applet_id,
            method_name,
            err_msg: err,
        })
    }
    /// Creates a [`WeilError::CrossAppletCallResultDeserializationError`] from an applet id, method name and `serde_json` error.
    pub fn new_cross_applet_call_result_deserialization_error(
        applet_id: String,
        method_name: String,
        serde_error: serde_json::Error,
    ) -> Self {
        Self::CrossAppletCallResultDeserializationError(AppletCallError {
            applet_id,
            method_name,
            err_msg: serde_error.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The VM produces and reads these errors, so their JSON must not change.
    #[test]
    fn applet_call_errors_keep_their_wire_names() {
        let (id, method) = (|| "id".to_string(), || "get".to_string());
        let bad_json = serde_json::from_str::<u8>("x").unwrap_err();
        let errors = [
            (
                "ContractMethodExecutionError",
                WeilError::new_applet_method_execution_error(id(), method(), "boom"),
            ),
            (
                "InvalidCrossContractCallError",
                WeilError::new_invalid_cross_applet_call_error(id(), method(), "boom".into()),
            ),
            (
                "CrossContractCallResultDeserializationError",
                WeilError::new_cross_applet_call_result_deserialization_error(
                    id(),
                    method(),
                    bad_json,
                ),
            ),
        ];

        for (name, err) in errors {
            let json = serde_json::to_value(&err).unwrap();
            assert_eq!(json[name]["contract_id"], "id");
            assert_eq!(json[name]["method_name"], "get");

            let back: WeilError = serde_json::from_value(json).unwrap();
            assert_eq!(back.to_string(), err.to_string());
        }
    }
}
