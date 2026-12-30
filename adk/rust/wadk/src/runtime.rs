//! # Weil WASM Runtime bridge and collection memory utilities
//!
//! This module defines the typed, ergonomic façade over the host-provided
//! (`wasm_import_module = "env"`) runtime for Weil applets. It includes:
//!
//! - **FFI bindings** for collection access, contract calls, logging, time/ID, etc.
//! - **Length-prefixed memory helpers** to pass data across the WASM boundary
//! - **`Memory`** helpers: type-safe collection read/write/delete and prefix scans
//! - **`Runtime`** helpers: state/args retrieval, cross-contract calls, logging, task spawn, etc.
//! - **`WeilValue`**: a small result wrapper for returning `(optional state, ok value)`
//!
//! ## Shared memory layout
//! Host return values follow this layout (little-endian):
//!
//! ```text
//! | ERROR (1 byte) | LEN (u32 LE) | BYTES (LEN bytes of UTF-8 JSON) |
//! ```
//!
//! The helpers here (e.g., `read_bytes_from_memory`) enforce that contract and surface
//! errors are represented as serialized `WeilError` when `ERROR == 1`.
//!
//! ## Safety
//! All `extern "C"` calls are `unsafe` and must be paired with a single call to
//! `read_bytes_from_memory` to copy/interpret the returned buffer in guest memory.
//! Each unsafe call is annotated with a `// SAFETY:` comment summarizing assumptions.

use crate::{
    basicutils::{is_valid_key, INVALID_KEY_ERROR},
    errors::WeilError,
    utils::{AppletDetails, ParsedTimeInterval, StateArgsValue, StateResultValue},
};
use crate::{collections::trie::map::WeilTriePrefixMap, traits::WeilType};
use anyhow::Result;
use async_executor::LocalExecutor;
use futures_lite::future::block_on;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{future::Future, mem::ManuallyDrop, ptr};

/// Lets `WeilValue::try_raw` serialize values of two different types through
/// one closure.
mod erased {
    pub(super) trait Serialize {
        fn to_json(&self) -> serde_json::Result<String>;
    }

    impl<T: serde::Serialize> Serialize for T {
        fn to_json(&self) -> serde_json::Result<String> {
            serde_json::to_string(self)
        }
    }
}

// Raw FFI surface from the host runtime.
//
// > **Do not** use these directly in applets. Prefer the safe wrappers in
// > [`Memory`] and [`Runtime`].
#[link(wasm_import_module = "env")]
extern "C" {
    fn write_collection(key: i32, val: i32);
    fn delete_collection(key: i32) -> i32;
    fn read_collection(key: i32) -> i32;
    fn read_bulk_collection(prefix: i32) -> i32;
    fn write_collection_with_suffix(key: i32, val: i32, row_suffix: i32);
    fn delete_collection_with_suffix(key: i32, row_suffix: i32) -> i32;
    fn read_collection_with_suffix(key: i32, row_suffix: i32) -> i32;
    fn read_bulk_collection_with_suffix(prefix: i32, row_suffix: i32) -> i32;
    fn read_collection_keys(prefix: i32) -> i32;
    fn read_collection_keys_with_suffix(prefix: i32, row_suffix: i32) -> i32;
    fn read_items_with_suffix(items_json: i32, row_suffix: i32) -> i32;
    fn read_items(items_json: i32) -> i32;
    fn read_bulk_collection_with_range_and_suffix(
        start_key: i32,
        end_key: i32,
        row_suffix: i32,
    ) -> i32;
    fn get_state_and_args() -> i32;
    fn get_sender() -> i32;
    fn get_block_height() -> i32;
    fn get_block_timestamp() -> i32;
    fn get_contract_id() -> i32;
    fn set_state_and_result(ptr: i32);
    fn call_contract(ptr: i32) -> i32;
    fn call_xpod_contract(ptr: i32) -> i32;
    fn debug_log(log: i32);
    fn uuid() -> i32;
    fn uuid_raw() -> i32;
    fn applet_addr_for_name(name: i32) -> i32;
    fn get_applet_details(applet_id: i32) -> i32;
    fn attest(org: i32, wallet_addr: i32, txn_id: i32, claim_data: i32, webhook: i32) -> i32;
    fn get_txn_instantiator_addr() -> i32;
    fn get_org() -> i32;
    fn get_txn_id() -> i32;
    fn get_txn_from_addr(txn_id: i32) -> i32;
    fn prove_transaction(txn_id: i32) -> i32;
    fn prove_transaction_result(txn_id: i32) -> i32;
    fn prove_trace(trace_id: i32) -> i32;
    fn get_pod_id_from_address(wallet_addr: i32) -> i32;
    fn list_contract_transactions(ptr: i32) -> i32;
    fn aggregate_contract_transactions(ptr: i32) -> i32;
    fn audit(audit_params: i32) -> i32;
    fn parse_human_time(s: i32) -> i32;
}

/// Wrapper for returning an optional state and a success value from a contract call.
///
/// Use [`WeilValue::raw`] to convert into the wire format [`StateResultValue`].
#[derive(Debug, Serialize, Deserialize)]
pub struct WeilValue<T, U> {
    /// Optional state to be persisted alongside the result.
    pub state: Option<T>,
    /// The successful return value.
    pub ok_val: U,
}

impl<T, U> WeilValue<T, U> {
    /// Construct a `WeilValue` containing only an OK value (no state update).
    pub fn new_with_ok_value(val: U) -> Self {
        WeilValue {
            state: None,
            ok_val: val,
        }
    }

    /// Construct a `WeilValue` containing both state and OK value.
    pub fn new_with_state_and_ok_value(state: T, val: U) -> Self {
        WeilValue {
            state: Some(state),
            ok_val: val,
        }
    }

    /// Returns `true` if this value includes a state payload.
    pub fn has_state(&self) -> bool {
        self.state.is_some()
    }
}

impl<T: Serialize, U: Serialize> WeilValue<T, U> {
    /// Convert to the host contract result envelope [`StateResultValue`].
    ///
    /// Serializes both `state` (if present) and `ok_val` into JSON strings as required
    /// by the host runtime.
    ///
    /// # Panics
    /// If the state or value cannot be serialized to JSON (e.g. a map with
    /// non-string keys). [`Runtime::set_state_and_result`] reports this as an
    /// error result instead.
    pub fn raw(&self) -> StateResultValue {
        self.try_raw()
            .unwrap_or_else(|err| panic!("WeilValue could not be serialized: {}", err))
    }

    fn try_raw(&self) -> Result<StateResultValue, WeilError> {
        let to_json = |what: &str, value: &dyn erased::Serialize| {
            value.to_json().map_err(|err| {
                WeilError::GenericError(format!(
                    "{} could not be serialized to JSON: {}",
                    what, err
                ))
            })
        };

        Ok(StateResultValue::new(
            self.state
                .as_ref()
                .map(|state| to_json("contract state", state))
                .transpose()?,
            to_json("result", &self.ok_val)?,
        ))
    }
}

// Memory Layout for WASM memory shared between mmodule and host
// |ERROR ||LENGTH||VALID UTF-8 ENCODED STRING BYTES|
// |1 BYTE||4 BYTE||LENGTH BYTES ...................|

/// Read a host-returned, length-prefixed UTF-8 buffer and map to `Result<String, WeilError>`.
///
/// Interprets error sentinel values (`-1`, `-2`, `-3`) and the first byte flag:
/// - If `ERROR == 0`, returns the JSON string.
/// - If `ERROR == 1`, deserializes and returns a [`WeilError`].
///
/// # Errors
/// Returns a `WeilError` if the host surface indicates an error or if the buffer fails to parse.
///
/// # Safety
/// `ptr` must be the return value of a WeilChain host import made during the
/// current call: either one of the documented negative sentinels, or a pointer
/// to a buffer the host allocated through this module's `__new` export holding
/// `[flag: u8][len: u32 LE][len bytes]`. The buffer is read once and copied.
pub(crate) unsafe fn read_bytes_from_memory(ptr: i32) -> Result<String, WeilError> {
    match ptr {
        -1 => {
            return Err(WeilError::InvalidWasmModuleError(
                "WASM size limit reached".to_owned(),
            ))
        }
        -2 => {
            return Err(WeilError::InvalidWasmModuleError(
                "invalid __new function export in module".to_owned(),
            ))
        }
        -3 => {
            return Err(WeilError::InvalidWasmModuleError(
                "invalid __free function export in module".to_owned(),
            ))
        }
        _ => {}
    };

    let ptr = ptr as *mut u8;
    // SAFETY: `ptr` is not a sentinel (checked above), so the host returned a
    // buffer allocated through this module's `__new` export holding at least
    // the 1-byte error flag and the 4-byte length.
    let is_error = unsafe { *ptr };
    let mut len_buffer = [0u8; 4];

    // SAFETY: `ptr` is a valid host-provided buffer with at least 1 + 4 + LEN bytes.
    unsafe {
        ptr::copy_nonoverlapping(ptr.add(1), len_buffer.as_mut_ptr(), 4);
    }

    let len = u32::from_le_bytes(len_buffer) as usize;

    // let mut buffer: Vec<u8> = Vec::with_capacity(len as usize);
    let mut buffer: Vec<u8> = vec![0; len];

    // SAFETY: Source points to `ptr + 5` for `len` bytes; destination is sized to `len`.
    unsafe {
        ptr::copy_nonoverlapping(ptr.add(1 + 4), buffer.as_mut_ptr(), len);
    }

    let serialized_str = String::from_utf8(buffer).map_err(|err| {
        WeilError::InvalidDataReceivedError(format!("host returned non UTF-8 data: {}", err))
    })?;

    if is_error == 0 {
        Ok(serialized_str)
    } else {
        Err(
            serde_json::from_str::<WeilError>(&serialized_str).unwrap_or_else(|err| {
                WeilError::InvalidDataReceivedError(format!(
                    "host returned an undecodable error ({}): {}",
                    err, serialized_str
                ))
            }),
        )
    }
}

/// Serialize a `Result<T, WeilError>` into the length-prefixed host wire format.
///
/// When `Ok`, encodes the value as JSON with error flag `0`.
/// When `Err`, encodes the [`WeilError`] as JSON with error flag `1`.
pub(crate) fn get_length_prefixed_bytes_from_result<T: Serialize>(
    payload: Result<T, WeilError>,
) -> Vec<u8> {
    let encode_err =
        |err: &WeilError| serde_json::to_string(err).expect("WeilError always serializes to JSON");

    let (serialized_payload, is_error) = match payload {
        Ok(payload) => match serde_json::to_string(&payload) {
            Ok(json) => (json, 0),
            // A value that cannot be represented as JSON is reported to the
            // caller as an error instead of trapping.
            Err(err) => (
                encode_err(&WeilError::GenericError(format!(
                    "result could not be serialized to JSON: {}",
                    err
                ))),
                1,
            ),
        },
        Err(err) => (encode_err(&err), 1),
    };

    get_length_prefixed_bytes_from_string(&serialized_payload, is_error)
}

/// Serialize a `&str` into the length-prefixed host wire format with explicit error flag.
///
/// Layout: `[is_error: u8] [len: u32 LE] [payload bytes...]`.
pub(crate) fn get_length_prefixed_bytes_from_string(payload: &str, is_error: u8) -> Vec<u8> {
    let payload_bytes = payload.as_bytes();
    let len = payload_bytes.len() as u32;
    let mut buffer: Vec<u8> = Vec::with_capacity(1 + 4 + len as usize);

    buffer.push(is_error);
    buffer.extend_from_slice(&len.to_le_bytes());
    buffer.extend_from_slice(payload_bytes);

    buffer
}

/// Decode a value read back from applet storage.
///
/// # Panics
/// If the stored JSON does not match `V`, which means the applet's storage
/// schema changed incompatibly; continuing would corrupt state.
fn decode_stored<V: DeserializeOwned>(location: &str, buffer: &str) -> V {
    serde_json::from_str(buffer).unwrap_or_else(|err| {
        panic!(
            "value stored at `{}` does not deserialize as `{}`: {}",
            location,
            std::any::type_name::<V>(),
            err
        )
    })
}

/// Encode a value for a collection write, refusing values that are not
/// representable as JSON rather than storing an error marker in their place.
fn encode_stored_value<V: Serialize>(key: &str, val: &V) -> Result<Vec<u8>, String> {
    let json = serde_json::to_string(val).map_err(|err| {
        format!(
            "value for collection key `{}` could not be serialized to JSON: {}",
            key, err
        )
    })?;

    Ok(get_length_prefixed_bytes_from_string(&json, 0))
}

/// Read a value the host is required to provide for every call.
///
/// # Panics
/// If the host call fails, which means the WeilChain VM broke its contract
/// with the applet; there is nothing the applet could do to recover.
///
/// # Safety
/// As for [`read_bytes_from_memory`].
unsafe fn host_value(what: &str, ptr: i32) -> String {
    // SAFETY: forwarded from this function's own contract.
    unsafe { read_bytes_from_memory(ptr) }
        .unwrap_or_else(|err| panic!("host failed to provide {}: {}", what, err))
}

/// `Memory` is used to provide type-safe APIs for implementing `Weil` Collections.
///
/// It wraps host FFI for collection operations and performs JSON (de)serialization.
pub(crate) struct Memory;

/// Validate that a collection key does not contain
/// invalid characters.
fn validate_collection_key(key: &str) -> Result<(), String> {
    if is_valid_key(key) {
        Ok(())
    } else {
        Err(INVALID_KEY_ERROR.to_string())
    }
}

impl Memory {
    /// Insert or overwrite a collection entry at `key` with serialized `val`.
    pub fn write_collection<V: Serialize>(key: String, val: V) -> Result<(), String> {
        validate_collection_key(&key)?;

        let raw_key = get_length_prefixed_bytes_from_string(&key, 0);
        let raw_val = encode_stored_value(&key, &val)?;

        // SAFETY: Both buffers are valid length-prefixed byte slices in WASM memory.
        unsafe { write_collection(raw_key.as_ptr() as _, raw_val.as_ptr() as _) };

        Ok(())
    }

    /// Delete a collection entry and (optionally) return its previous value.
    ///
    /// Returns `None` when no value was present (as indicated by the host error variant).
    pub fn delete_collection<V: DeserializeOwned>(key: String) -> Option<V> {
        let raw_key = get_length_prefixed_bytes_from_string(&key, 0);
        // SAFETY: `raw_key` is a valid length-prefixed buffer; host returns a status/result pointer.
        let ptr = unsafe { delete_collection(raw_key.as_ptr() as _) };

        // SAFETY: `ptr` was just returned by the host import called above.
        match unsafe { read_bytes_from_memory(ptr) } {
            Ok(buffer) => Some(decode_stored::<V>(&key, &buffer)),
            Err(err) => {
                let WeilError::NoValueReturnedFromDeletingCollectionItem(_) = err else {
                    // any other error other than `KeyNotFoundInCollection` is the state of panic and
                    // program execution should just stops as probably there is nothing the developer
                    // can do by handling other variants if we would have returned it instead of panic
                    panic!(
                        "panic occurred while deletion of collection key `{}` => {}",
                        key, err
                    )
                };

                None
            }
        }
    }

    /// Read a collection entry by `key`, returning `None` if the key does not exist.
    pub fn read_collection<V: DeserializeOwned>(key: String) -> Option<V> {
        let raw_key = get_length_prefixed_bytes_from_string(&key, 0);
        // SAFETY: `raw_key` is a valid length-prefixed buffer; host returns a status/result pointer.
        let ptr = unsafe { read_collection(raw_key.as_ptr() as _) };

        // SAFETY: `ptr` was just returned by the host import called above.
        match unsafe { read_bytes_from_memory(ptr) } {
            Ok(buffer) => Some(decode_stored::<V>(&key, &buffer)),
            Err(err) => {
                let WeilError::KeyNotFoundInCollection(_) = err else {
                    // any other error other than `KeyNotFoundInCollection` is the state of panic and
                    // program execution should just stops as probably there is nothing the developer
                    // can do by handling other variants if we would have returned it instead of panic
                    panic!(
                        "panic occurred while reading collection key `{}` => {}",
                        key, err
                    )
                };

                None
            }
        }
    }

    /// Read all entries whose keys start with `prefix` as raw JSON string.
    fn read_bulk_collection(prefix: &str) -> Result<String, WeilError> {
        let raw_prefix = get_length_prefixed_bytes_from_string(prefix, 0);
        // SAFETY: `raw_prefix` is a valid length-prefixed buffer; host returns a status/result pointer.
        let ptr = unsafe { read_bulk_collection(raw_prefix.as_ptr() as _) };
        // SAFETY: `ptr` was just returned by the host import called above.
        let value = unsafe { read_bytes_from_memory(ptr) }?;

        Ok(value)
    }

    /// Read a prefix map for a trie from the collection, deserializing to [`WeilTriePrefixMap<T>`].
    ///
    /// Returns `None` if no entries match the prefix.
    pub fn read_prefix_for_trie<T: DeserializeOwned>(
        prefix: String,
    ) -> Option<WeilTriePrefixMap<T>> {
        match Memory::read_bulk_collection(&prefix) {
            Ok(buffer) => Some(decode_stored::<WeilTriePrefixMap<T>>(&prefix, &buffer)),
            Err(err) => {
                let WeilError::EntriesNotFoundInCollectionForKeysWithPrefix(_) = err else {
                    panic!(
                        "panic occurred while reading prefix `{}` for trie => {}",
                        prefix, err
                    )
                };

                None
            }
        }
    }

    /// Insert or overwrite a collection entry at `key` with serialized `val`
    /// targeting the partitioned row `{contract_id}_{row_suffix}`.
    pub fn write_collection_with_suffix<V: Serialize>(
        key: String,
        val: V,
        row_suffix: &str,
    ) -> Result<(), String> {
        validate_collection_key(&key)?;

        let raw_key = get_length_prefixed_bytes_from_string(&key, 0);
        let raw_val = encode_stored_value(&key, &val)?;
        let raw_suffix = get_length_prefixed_bytes_from_string(row_suffix, 0);

        // SAFETY: All three buffers are valid length-prefixed byte slices in WASM memory.
        unsafe {
            write_collection_with_suffix(
                raw_key.as_ptr() as _,
                raw_val.as_ptr() as _,
                raw_suffix.as_ptr() as _,
            )
        };

        Ok(())
    }

    /// Delete a collection entry from the partitioned row
    /// `{contract_id}_{row_suffix}` and (optionally) return its previous value.
    pub fn delete_collection_with_suffix<V: DeserializeOwned>(
        key: String,
        row_suffix: &str,
    ) -> Option<V> {
        let raw_key = get_length_prefixed_bytes_from_string(&key, 0);
        let raw_suffix = get_length_prefixed_bytes_from_string(row_suffix, 0);
        // SAFETY: Both buffers are valid length-prefixed buffers; host returns a status/result pointer.
        let ptr = unsafe {
            delete_collection_with_suffix(raw_key.as_ptr() as _, raw_suffix.as_ptr() as _)
        };

        // SAFETY: `ptr` was just returned by the host import called above.
        match unsafe { read_bytes_from_memory(ptr) } {
            Ok(buffer) => Some(decode_stored::<V>(&key, &buffer)),
            Err(err) => {
                let WeilError::NoValueReturnedFromDeletingCollectionItem(_) = err else {
                    panic!(
                        "panic occurred while deletion of collection key `{}` => {}",
                        key, err
                    )
                };

                None
            }
        }
    }

    /// Read a collection entry by `key` from the partitioned row
    /// `{contract_id}_{row_suffix}`, returning `None` if the key does not exist.
    pub fn read_collection_with_suffix<V: DeserializeOwned>(
        key: String,
        row_suffix: &str,
    ) -> Option<V> {
        let raw_key = get_length_prefixed_bytes_from_string(&key, 0);
        let raw_suffix = get_length_prefixed_bytes_from_string(row_suffix, 0);
        // SAFETY: Both buffers are valid length-prefixed buffers; host returns a status/result pointer.
        let ptr =
            unsafe { read_collection_with_suffix(raw_key.as_ptr() as _, raw_suffix.as_ptr() as _) };

        // SAFETY: `ptr` was just returned by the host import called above.
        match unsafe { read_bytes_from_memory(ptr) } {
            Ok(buffer) => Some(decode_stored::<V>(&key, &buffer)),
            Err(err) => {
                let WeilError::KeyNotFoundInCollection(_) = err else {
                    panic!(
                        "panic occurred while reading collection key `{}` => {}",
                        key, err
                    )
                };

                None
            }
        }
    }

    /// Read all entries whose keys start with `prefix` from the partitioned row
    /// `{contract_id}_{row_suffix}` as raw JSON string.
    fn read_bulk_collection_with_suffix(
        prefix: &str,
        row_suffix: &str,
    ) -> Result<String, WeilError> {
        let raw_prefix = get_length_prefixed_bytes_from_string(prefix, 0);
        let raw_suffix = get_length_prefixed_bytes_from_string(row_suffix, 0);
        // SAFETY: Both buffers are valid length-prefixed buffers; host returns a status/result pointer.
        let ptr = unsafe {
            read_bulk_collection_with_suffix(raw_prefix.as_ptr() as _, raw_suffix.as_ptr() as _)
        };
        // SAFETY: `ptr` was just returned by the host import called above.
        let value = unsafe { read_bytes_from_memory(ptr) }?;

        Ok(value)
    }

    /// Read a prefix map for a trie from the partitioned row
    /// `{contract_id}_{row_suffix}`, deserializing to [`WeilTriePrefixMap<T>`].
    pub fn read_prefix_for_trie_with_suffix<T: DeserializeOwned>(
        prefix: String,
        row_suffix: &str,
    ) -> Option<WeilTriePrefixMap<T>> {
        match Memory::read_bulk_collection_with_suffix(&prefix, row_suffix) {
            Ok(buffer) => Some(decode_stored::<WeilTriePrefixMap<T>>(&prefix, &buffer)),
            Err(err) => {
                let WeilError::EntriesNotFoundInCollectionForKeysWithPrefix(_) = err else {
                    panic!(
                        "panic occurred while reading prefix `{}` for trie => {}",
                        prefix, err
                    )
                };

                None
            }
        }
    }

    /// Exact-key multi-get against a partitioned row. Each entry in
    /// `items` is the FULL column key (not a prefix); the host returns
    /// every matching (key, value) on the row in one SQL query.
    fn read_items_with_suffix(items: &[String], row_suffix: &str) -> Result<String, WeilError> {
        let items_json =
            serde_json::to_string(items).map_err(|err| WeilError::GenericError(err.to_string()))?;
        let raw_items = get_length_prefixed_bytes_from_string(&items_json, 0);
        let raw_suffix = get_length_prefixed_bytes_from_string(row_suffix, 0);
        // SAFETY: Both buffers are valid length-prefixed buffers; host returns a status/result pointer.
        let ptr =
            unsafe { read_items_with_suffix(raw_items.as_ptr() as _, raw_suffix.as_ptr() as _) };
        // SAFETY: `ptr` was just returned by the host import called above.
        let value = unsafe { read_bytes_from_memory(ptr) }?;

        Ok(value)
    }

    /// No-suffix variant of `read_items_with_suffix`. Reads the default
    /// contract row by exact-key multi-get. Same wire shape as the
    /// with-suffix variant; just no row_suffix parameter.
    fn read_items(items: &[String]) -> Result<String, WeilError> {
        let items_json =
            serde_json::to_string(items).map_err(|err| WeilError::GenericError(err.to_string()))?;
        let raw_items = get_length_prefixed_bytes_from_string(&items_json, 0);
        // SAFETY: `raw_items` is a valid length-prefixed buffer; host returns a status/result pointer.
        let ptr = unsafe { read_items(raw_items.as_ptr() as _) };
        // SAFETY: `ptr` was just returned by the host import called above.
        let value = unsafe { read_bytes_from_memory(ptr) }?;
        Ok(value)
    }

    /// Read a typed prefix map for a trie from the partitioned row by
    /// an exact-key item list. Each entry in `items` is a full column
    /// key; the host returns the matching set as one
    /// [`WeilTriePrefixMap<T>`] in a single call.
    ///
    /// Used by aggregation queries that need a known set of records
    /// from a row in one shot — collapses N FFI crossings + N SQL
    /// queries into 1 + 1.
    pub fn read_items_for_trie_with_suffix<T: DeserializeOwned>(
        items: Vec<String>,
        row_suffix: &str,
    ) -> Option<WeilTriePrefixMap<T>> {
        match Memory::read_items_with_suffix(&items, row_suffix) {
            Ok(buffer) => Some(decode_stored::<WeilTriePrefixMap<T>>(row_suffix, &buffer)),
            Err(err) => {
                let WeilError::EntriesNotFoundInCollectionForKeysWithPrefix(_) = err else {
                    panic!(
                        "panic occurred while reading items `{:?}` for trie => {}",
                        items, err
                    )
                };

                None
            }
        }
    }

    /// Typed wrapper for `WeilMap` callers — returns a flat
    /// `std::collections::HashMap<storage_key, V>` from the partitioned
    /// row's exact-key multi-get. Reuses the existing
    /// `read_items_with_suffix` host fn; per-pair deserialization is
    /// handled by [`parse_items_as_map`].
    ///
    /// Companion to [`read_items_for_trie_with_suffix`] — same wire
    /// path, different return shape suited to `HashMap` callers.
    pub fn read_items_for_map_with_suffix<V: DeserializeOwned>(
        items: &[String],
        row_suffix: &str,
    ) -> Option<std::collections::HashMap<String, V>> {
        match Memory::read_items_with_suffix(items, row_suffix) {
            Ok(buffer) => parse_items_as_map(&buffer),
            Err(err) => {
                let WeilError::EntriesNotFoundInCollectionForKeysWithPrefix(_) = err else {
                    panic!(
                        "panic occurred while reading items `{:?}` for map (with suffix) => {}",
                        items, err
                    )
                };

                None
            }
        }
    }

    /// No-suffix variant of [`read_items_for_map_with_suffix`]. Reads
    /// the default contract row. Pairs with `WeilMap::getN(None, ...)`.
    pub fn read_items_for_map<V: DeserializeOwned>(
        items: &[String],
    ) -> Option<std::collections::HashMap<String, V>> {
        match Memory::read_items(items) {
            Ok(buffer) => parse_items_as_map(&buffer),
            Err(err) => {
                let WeilError::EntriesNotFoundInCollectionForKeysWithPrefix(_) = err else {
                    panic!(
                        "panic occurred while reading items `{:?}` for map => {}",
                        items, err
                    )
                };

                None
            }
        }
    }

    /// Read every logical key for a `WeilMap` whose stored column name
    /// starts with `prefix`. The host returns trimmed key payloads
    /// (`serde_json::to_string(K)`) so this wrapper deserializes each
    /// entry back into `K`.
    pub fn read_keys_for_map<K: DeserializeOwned>(prefix: String) -> Option<Vec<K>> {
        let raw_prefix = get_length_prefixed_bytes_from_string(&prefix, 0);
        // SAFETY: `raw_prefix` is a valid length-prefixed buffer; host returns a status/result pointer.
        let ptr = unsafe { read_collection_keys(raw_prefix.as_ptr() as _) };

        // SAFETY: `ptr` was just returned by the host import called above.
        match unsafe { read_bytes_from_memory(ptr) } {
            Ok(buffer) => parse_keys_as_vec(&buffer),
            Err(err) => {
                let WeilError::EntriesNotFoundInCollectionForKeysWithPrefix(_) = err else {
                    panic!(
                        "panic occurred while reading keys for map prefix `{}` => {}",
                        prefix, err
                    )
                };

                None
            }
        }
    }

    /// Partitioned-row variant of [`read_keys_for_map`].
    pub fn read_keys_for_map_with_suffix<K: DeserializeOwned>(
        prefix: String,
        row_suffix: &str,
    ) -> Option<Vec<K>> {
        let raw_prefix = get_length_prefixed_bytes_from_string(&prefix, 0);
        let raw_suffix = get_length_prefixed_bytes_from_string(row_suffix, 0);
        // SAFETY: Both buffers are valid length-prefixed buffers; host returns a status/result pointer.
        let ptr = unsafe {
            read_collection_keys_with_suffix(raw_prefix.as_ptr() as _, raw_suffix.as_ptr() as _)
        };

        // SAFETY: `ptr` was just returned by the host import called above.
        match unsafe { read_bytes_from_memory(ptr) } {
            Ok(buffer) => parse_keys_as_vec(&buffer),
            Err(err) => {
                let WeilError::EntriesNotFoundInCollectionForKeysWithPrefix(_) = err else {
                    panic!(
                        "panic occurred while reading keys for map prefix `{}` (with suffix) => {}",
                        prefix, err
                    )
                };

                None
            }
        }
    }

    /// Range variant of [`read_bulk_collection_with_suffix`]. Scans
    /// the partition row's columns over the closed byte-lex interval
    /// `[start_key, end_key]` in a single underlying SQL call.
    ///
    /// Constant-size FFI payload regardless of window width — three
    /// length-prefixed string buffers — versus the per-key item list
    /// that [`read_items_with_suffix`] requires.
    /// Use this when the column keys are lex-sortable (e.g. `pad_me`-
    /// padded numeric keys) and span a contiguous band.
    fn read_bulk_collection_with_range_and_suffix(
        start_key: &str,
        end_key: &str,
        row_suffix: &str,
    ) -> Result<String, WeilError> {
        let raw_start = get_length_prefixed_bytes_from_string(start_key, 0);
        let raw_end = get_length_prefixed_bytes_from_string(end_key, 0);
        let raw_suffix = get_length_prefixed_bytes_from_string(row_suffix, 0);
        // SAFETY: All three buffers are valid length-prefixed buffers;
        // host returns a status/result pointer through the standard
        // write_memory/read_memory plumbing.
        let ptr = unsafe {
            read_bulk_collection_with_range_and_suffix(
                raw_start.as_ptr() as _,
                raw_end.as_ptr() as _,
                raw_suffix.as_ptr() as _,
            )
        };
        // SAFETY: `ptr` was just returned by the host import called above.
        let value = unsafe { read_bytes_from_memory(ptr) }?;
        Ok(value)
    }

    /// Read a prefix map for a trie from the partitioned row covering
    /// every column whose key lies in the closed byte-lex interval
    /// `[start_key, end_key]`. ONE host call, ONE SQL query, constant-
    /// size args.
    ///
    /// Companion to [`read_items_for_trie_with_suffix`] — pick the
    /// range form when the window is a contiguous lex band (the typical
    /// case for `pad_me`-padded day keys spanning a date window) and
    /// the prefix form when the window is a non-contiguous set of
    /// prefixes.
    pub fn read_range_for_trie_with_suffix<T: DeserializeOwned>(
        start_key: String,
        end_key: String,
        row_suffix: &str,
    ) -> Option<WeilTriePrefixMap<T>> {
        match Memory::read_bulk_collection_with_range_and_suffix(&start_key, &end_key, row_suffix) {
            Ok(buffer) => Some(decode_stored::<WeilTriePrefixMap<T>>(&start_key, &buffer)),
            Err(err) => {
                let WeilError::EntriesNotFoundInCollectionForKeysWithPrefix(_) = err else {
                    panic!(
                        "panic occurred while reading range `{}~{}` for trie => {}",
                        start_key, end_key, err
                    )
                };

                None
            }
        }
    }
}

/// Reshape the host's exact-key multi-get response into a
/// `HashMap<storage_key, V>` for `WeilMap` callers.
///
/// Wire format from the host (`read_items_*_from_db`) is
/// `Vec<(storage_key, value_json)>` — same shape used by the trie's
/// typed wrapper. We parse the outer Vec, then deserialize each
/// `value_json` into V before populating the map. Pairs with malformed
/// JSON values are silently skipped (matches the trie's
/// `serde_json::from_str(...).unwrap()` pattern but doesn't panic on
/// best-effort batch reads).
fn parse_items_as_map<V: DeserializeOwned>(
    buffer: &str,
) -> Option<std::collections::HashMap<String, V>> {
    let pairs: Vec<(String, String)> = serde_json::from_str(buffer).ok()?;
    let mut out = std::collections::HashMap::with_capacity(pairs.len());
    for (sk, v_json) in pairs {
        if let Ok(v) = serde_json::from_str::<V>(&v_json) {
            out.insert(sk, v);
        }
    }
    Some(out)
}

/// Parse the host key-list response into typed `WeilMap` keys.
fn parse_keys_as_vec<K: DeserializeOwned>(buffer: &str) -> Option<Vec<K>> {
    let raw_keys: Vec<String> = serde_json::from_str(buffer).ok()?;
    Some(
        raw_keys
            .into_iter()
            .filter_map(|key| serde_json::from_str::<K>(&key).ok())
            .collect(),
    )
}

/// Arguments envelope for cross-contract calls over FFI.
#[derive(Serialize)]
struct CrossContractCallArgs {
    id: String,
    method_name: String,
    method_args: String,
}

/// A manually-managed memory segment used for host allocations.
///
/// Backed by `Vec<u8>` inside a [`ManuallyDrop`] to control ownership explicitly.
pub(crate) struct MemorySegment(ManuallyDrop<Vec<u8>>);

impl MemorySegment {
    /// Create a new uninitialized segment with capacity `len`.
    fn new(len: usize) -> Self {
        MemorySegment(ManuallyDrop::new(Vec::with_capacity(len)))
    }
}

/// The organization context a transaction was signed under, as returned by
/// [`Runtime::org`].
///
/// Carried in the signed transaction header rather than passed as a method
/// argument, so every applet sees the same value without threading it through
/// its API. See [`Runtime::org`] for why this is a claim, not authorization.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct OrgContext {
    /// Organization identity name, e.g. `"weil"`.
    pub org: String,
    /// Subgroup within the organization, e.g. `"engg"`. `None` at org level.
    pub subgroup: Option<String>,
}

impl OrgContext {
    /// Dotted scope used as a storage row suffix: `"engg.weil"`, or `"weil"`
    /// when there is no subgroup.
    pub fn scope(&self) -> String {
        match self.subgroup.as_deref().filter(|s| !s.is_empty()) {
            Some(sg) => format!("{}.{}", sg, self.org),
            None => self.org.clone(),
        }
    }

    /// Fully-qualified WNS name of this org's Identity applet: `"identity::weil"`.
    /// Pass to [`Runtime::contract_id_for_name`] to resolve an address.
    pub fn identity_name(&self) -> String {
        format!("identity::{}", self.org)
    }

    /// Identity key for a wallet under this context: `"engg_<wallet>"` for a
    /// subgroup member, or the bare wallet address at org level.
    pub fn qualified_key(&self, wallet_addr: &str) -> String {
        match self.subgroup.as_deref().filter(|s| !s.is_empty()) {
            Some(sg) => format!("{}_{}", sg, wallet_addr),
            None => String::from(wallet_addr),
        }
    }
}

/// High-level runtime façade for Weil applets.
///
/// Provides safe wrappers for contract state/args access, cross-contract calls,
/// logging, scheduling, and result emission.
#[derive(Debug)]
pub struct Runtime;

impl Runtime {
    /// Allocate a raw buffer of size `len` in guest memory and return its pointer.
    ///
    /// Intended for host to write into during FFI transfers. Called by the
    /// `__new` export that `#[smart_contract]` generates; not for applet code.
    #[doc(hidden)]
    pub fn allocate(len: usize) -> *mut u8 {
        let mut v = MemorySegment::new(len);

        v.0.as_mut_ptr()
    }

    /// Deallocate a buffer previously allocated via [`Runtime::allocate`].
    ///
    /// Called by the `__free` export that `#[smart_contract]` generates; not
    /// for applet code. `ptr` and `len` must come from a matching
    /// [`Runtime::allocate`] call that has not been freed yet.
    ///
    /// # Safety
    /// `ptr` must have been returned by `Runtime::allocate(len)` with this
    /// same `len`, and must not have been passed to `deallocate` before.
    #[doc(hidden)]
    pub unsafe fn deallocate(ptr: usize, len: usize) {
        let ptr = ptr as *mut u8;
        // SAFETY: the host only calls `__free` with a pointer it received from
        // `__new(len)` for this same `len`, i.e. a leaked
        // `Vec::<u8>::with_capacity(len)`; rebuilding the `Vec` reclaims exactly
        // that allocation, and any byte pattern is a valid `u8`.
        _ = unsafe { Vec::from_raw_parts(ptr, len, len) }; // this takes the ownership of the underlying buffer and then drops it
    }

    /// Retrieve the **current contract state** deserialized as `T`.
    ///
    /// # Panics
    /// If the host does not provide the state, or the stored state does not
    /// deserialize as `T` (an incompatible state schema change).
    pub fn state<T: WeilType>() -> T {
        // SAFETY: `get_state_and_args` returns a valid pointer to the shared state+args buffer.
        let ptr = unsafe { get_state_and_args() };

        // SAFETY: `ptr` was just returned by the host import called above.
        let raw_state_and_args = unsafe { host_value("the contract state and arguments", ptr) };
        let state_args = serde_json::from_str::<StateArgsValue>(&raw_state_and_args)
            .unwrap_or_else(|err| {
                panic!("host sent a malformed state/arguments envelope: {}", err)
            });

        decode_stored::<T>("contract state", &state_args.state)
    }

    /// Retrieve **call arguments** as `T`.
    ///
    /// # Errors
    /// If the arguments do not deserialize as `T`.
    ///
    /// # Panics
    /// If the host does not provide the call arguments.
    pub fn args<T: DeserializeOwned>() -> Result<T, serde_json::Error> {
        // SAFETY: `get_state_and_args` returns a valid pointer to the shared state+args buffer.
        let ptr = unsafe { get_state_and_args() };

        // SAFETY: `ptr` was just returned by the host import called above.
        let raw_state_and_args = unsafe { host_value("the contract state and arguments", ptr) };
        let state_args = serde_json::from_str::<StateArgsValue>(&raw_state_and_args)
            .unwrap_or_else(|err| {
                panic!("host sent a malformed state/arguments envelope: {}", err)
            });

        serde_json::from_str(&state_args.args)
    }

    /// Retrieve both **state** and **args** together. Only the argument half
    /// can fail, as the second tuple element.
    ///
    /// # Panics
    /// As for [`Runtime::state`].
    pub fn state_and_args<T: WeilType, U: DeserializeOwned>() -> (T, Result<U, serde_json::Error>) {
        // SAFETY: `get_state_and_args` returns a valid pointer to the shared state+args buffer.
        let ptr = unsafe { get_state_and_args() };

        // SAFETY: `ptr` was just returned by the host import called above.
        let raw_state_and_args = unsafe { host_value("the contract state and arguments", ptr) };
        let state_args = serde_json::from_str::<StateArgsValue>(&raw_state_and_args)
            .unwrap_or_else(|err| {
                panic!("host sent a malformed state/arguments envelope: {}", err)
            });

        let state = decode_stored::<T>("contract state", &state_args.state);
        let args = serde_json::from_str::<U>(&state_args.args);

        (state, args)
    }

    /// Returns contract identifier of the executing WeilApplet.
    pub fn contract_id() -> String {
        // SAFETY: `get_contract_id` returns a valid pointer to a UTF-8 JSON string.
        let ptr = unsafe { get_contract_id() };

        // SAFETY: `ptr` was just returned by the host import called above.
        unsafe { host_value("the contract id", ptr) }
    }

    /// Returns the address/identifier of the **caller** who invoked this method.
    ///
    /// - End-user contexts (wallet/dapp): returns the caller's address.
    /// - Cross-contract calls: returns the caller contract ID.
    pub fn sender() -> String {
        // SAFETY: `get_sender` returns a valid pointer to a UTF-8 JSON string.
        let ptr = unsafe { get_sender() };

        // SAFETY: `ptr` was just returned by the host import called above.
        unsafe { host_value("the sender", ptr) }
    }

    /// Returns the address of the wallet that initiated the transaction.
    ///
    /// Unlike [`Runtime::sender`], this stays the same across cross-contract calls.
    ///
    /// # Panics
    /// If the host fails to provide the transaction origin.
    pub fn origin() -> String {
        // SAFETY: `get_txn_instantiator_addr` is a WeilChain host import taking no arguments; it only
        // returns a pointer, which `read_bytes_from_memory` validates.
        let ptr = unsafe { get_txn_instantiator_addr() };

        // SAFETY: `ptr` was just returned by the host import called above.
        unsafe { host_value("the transaction origin", ptr) }
    }

    /// Returns the organization context the signing wallet is acting under, or
    /// `None` when the transaction carries no org. A host failure or malformed
    /// org also reads as `None`, so code that requires an org fails closed.
    ///
    /// Follows [`Runtime::origin`] semantics, not [`Runtime::sender`]: the value
    /// comes from the transaction header, so it stays the originating wallet's
    /// org across cross-contract calls rather than shifting to the caller.
    ///
    /// # This is a claim, not proof of membership
    ///
    /// The platform holds no wallet → org mapping; the client supplies this from
    /// its wallet and it is covered by the transaction signature. That makes it
    /// authentic (the wallet really did assert it, and nobody altered it in
    /// transit) but *not* authorization. Before granting org-scoped authority,
    /// still verify the caller against this org's Identity applet:
    ///
    /// ```ignore
    /// let org = Runtime::org().ok_or("no org context")?;
    /// let identity = Runtime::contract_id_for_name(&org.identity_name())?;
    /// // then check key_has_purpose for org.qualified_key(&Runtime::origin())
    /// ```
    ///
    /// Note that query-kind methods are not signature-verified by the node, so
    /// on a query this value is unauthenticated (as is `origin()`).
    pub fn org() -> Option<OrgContext> {
        // SAFETY: `get_org` is a WeilChain host import taking no arguments; it only
        // returns a pointer, which `read_bytes_from_memory` validates.
        let ptr = unsafe { get_org() };
        // SAFETY: `ptr` was just returned by the host import called above.
        let json = unsafe { read_bytes_from_memory(ptr) }.ok()?;

        serde_json::from_str(&json).ok()?
    }

    /// Returns the id of the current transaction.
    ///
    /// # Panics
    /// If the host fails to provide the transaction id.
    pub fn get_txn_id() -> String {
        // SAFETY: `get_txn_id` is a WeilChain host import taking no arguments; it only
        // returns a pointer, which `read_bytes_from_memory` validates.
        let ptr = unsafe { get_txn_id() };

        // SAFETY: `ptr` was just returned by the host import called above.
        unsafe { host_value("the transaction id", ptr) }
    }

    /// Resolve an applet name to its contract identifier.
    pub fn contract_id_for_name(name: &str) -> Result<String, String> {
        let raw_name = get_length_prefixed_bytes_from_string(name, 0);
        // SAFETY: `raw_name` is a valid length-prefixed buffer; host returns a pointer to the ID string.
        let ptr = unsafe { applet_addr_for_name(raw_name.as_ptr() as _) };
        // SAFETY: `ptr` was just returned by the host import called above.
        let Ok(applet_id) = (unsafe { read_bytes_from_memory(ptr) }) else {
            return Err(format!("Failed to resolve applet name '{}'", name));
        };

        Ok(applet_id)
    }

    /// Parse a human-readable time span (e.g. `"last 24 hours"`, `"yesterday"`)
    /// into an absolute interval, using the host's time parser.
    ///
    /// # Errors
    /// If the host reports an error, or its reply is not a [`ParsedTimeInterval`].
    pub fn parse_human_time(s: &str) -> Result<ParsedTimeInterval, WeilError> {
        let raw_input = get_length_prefixed_bytes_from_string(s, 0);
        // SAFETY: `raw_input` is a valid length-prefixed buffer that outlives this
        // synchronous host call; the host returns a pointer to a JSON reply.
        let ptr = unsafe { parse_human_time(raw_input.as_ptr() as _) };
        // SAFETY: `ptr` was just returned by the host import called above.
        let serialized = unsafe { read_bytes_from_memory(ptr) }?;

        serde_json::from_str(&serialized).map_err(|err| {
            WeilError::InvalidDataReceivedError(format!(
                "host returned an invalid time interval: {}",
                err
            ))
        })
    }

    /// Returns meta details for the provided applet id.
    ///
    /// Deserializes the host return into [`AppletDetails`], mapping decode failures
    /// into an appropriate [`WeilError`].
    pub fn get_applet_details(applet_id: &str) -> Result<AppletDetails, WeilError> {
        let raw_applet_id = get_length_prefixed_bytes_from_string(applet_id, 0);
        // SAFETY: `raw_applet_id` is a valid length-prefixed buffer; host returns a JSON pointer.
        let ptr = unsafe { get_applet_details(raw_applet_id.as_ptr() as _) };
        // SAFETY: `ptr` was just returned by the host import called above.
        let applet_details_serialized = unsafe { read_bytes_from_memory(ptr) }?;

        let applet_details = serde_json::from_str::<AppletDetails>(&applet_details_serialized)
            .map_err(|err| {
                WeilError::InvalidWasmModuleError(format!(
                    "Failed to deserialize applet details for applet_id '{}': {}",
                    applet_id, err
                ))
            })?;
        Ok(applet_details)
    }

    /// Returns `Ledger` contract identifier.
    pub(crate) fn ledger_contract_id() -> String {
        Runtime::contract_id_for_name("Ledger")
            .unwrap_or_else(|err| panic!("the platform Ledger applet is always deployed: {}", err))
    }

    /// Returns the current **block height** (deterministic across nodes in a pod).
    pub fn block_height() -> u64 {
        // SAFETY: `get_block_height` returns a pointer to a UTF-8 stringified integer.
        let ptr = unsafe { get_block_height() };
        // SAFETY: `ptr` was just returned by the host import called above.
        let value = unsafe { host_value("the block height", ptr) };

        value.parse().unwrap_or_else(|err| {
            panic!("host sent a non-numeric block height `{}`: {}", value, err)
        })
    }

    /// Returns the current **block timestamp** (deterministic across nodes in a pod).
    pub fn block_timestamp() -> String {
        // SAFETY: `get_block_timestamp` returns a pointer to a UTF-8 JSON string timestamp.
        let ptr = unsafe { get_block_timestamp() };

        // SAFETY: `ptr` was just returned by the host import called above.
        unsafe { host_value("the block timestamp", ptr) }
    }

    /// Call a method of another **WeilApplet on the same pod** and deserialize its result to `R`.
    ///
    /// This is the *intra-pod* (synchronous) cross-contract call.
    ///
    /// # Errors
    /// - Returns `anyhow::Error` wrapping a [`WeilError`] if the host signals an error.
    /// - Returns deserialization errors as a cross-contract result decoding error.
    pub fn call_contract<R: DeserializeOwned>(
        contract_id: String,
        method_name: String,
        method_args: Option<String>,
    ) -> anyhow::Result<R> {
        let args = CrossContractCallArgs {
            id: contract_id.clone(),
            method_name: method_name.clone(),
            method_args: match method_args {
                Some(args) => args,
                None => "{}".to_string(),
            },
        };

        let args_buf = get_length_prefixed_bytes_from_result(Ok(args));
        // SAFETY: `args_buf` is a valid length-prefixed buffer; host returns a JSON result pointer.
        let result_ptr = unsafe { call_contract(args_buf.as_ptr() as _) };
        // SAFETY: `result_ptr` was just returned by the host import called above.
        let serialized_result = unsafe { read_bytes_from_memory(result_ptr) }?;

        match serde_json::from_str::<R>(&serialized_result) {
            Ok(result) => Ok(result),
            Err(err) => Err(
                WeilError::new_cross_contract_call_result_deserialization_error(
                    contract_id,
                    method_name,
                    err,
                )
                .into(),
            ),
        }
    }

    /// Start an **xpod** (cross-pod) contract call and return a unique identifier for the invocation.
    ///
    /// This is a two-phase mechanism (`main` + `callback`). Call this from the `main` phase.
    /// The returned ID is also provided to the `callback` to correlate results.
    pub fn call_xpod_contract(
        contract_id: String,
        method_name: String,
        method_args: Option<String>,
    ) -> anyhow::Result<String> {
        let args = CrossContractCallArgs {
            id: contract_id.clone(),
            method_name: method_name.clone(),
            method_args: match method_args {
                Some(args) => args,
                None => "{}".to_string(),
            },
        };

        let args_buf = get_length_prefixed_bytes_from_result(Ok(args));
        // SAFETY: `args_buf` is a valid length-prefixed buffer; host returns a string ID pointer.
        let result_ptr = unsafe { call_xpod_contract(args_buf.as_ptr() as _) };
        // SAFETY: `result_ptr` was just returned by the host import called above.
        let xpod_id = unsafe { read_bytes_from_memory(result_ptr) }?;

        Ok(xpod_id)
    }

    /// Write a debug log line into the platform’s pod nodes.
    pub fn debug_log(log: &str) {
        let raw_log = get_length_prefixed_bytes_from_result(Ok(log));
        // SAFETY: `raw_log` is a valid length-prefixed buffer; host consumes it synchronously.
        unsafe { debug_log(raw_log.as_ptr() as _) };
    }

    /// Returns the sender address of the transaction `txn_id`.
    ///
    /// # Errors
    /// [`WeilError::InvalidWasmModuleError`] if the host cannot resolve the transaction.
    pub fn get_txn_from_addr(txn_id: String) -> Result<String, WeilError> {
        let raw_txn_id = get_length_prefixed_bytes_from_string(&txn_id, 0);
        // SAFETY: `raw_txn_id` is a live length-prefixed buffer
        // that outlives this synchronous host call; `get_txn_from_addr` only reads it.
        let ptr = unsafe { get_txn_from_addr(raw_txn_id.as_ptr() as _) };
        // SAFETY: `ptr` was just returned by the host import called above.
        match unsafe { read_bytes_from_memory(ptr) } {
            Ok(addr) => Ok(addr),
            Err(err) => Err(WeilError::InvalidWasmModuleError(format!(
                "Failed to get txn from address for txn_id '{}': {}",
                txn_id, err
            ))),
        }
    }

    /// Proves that the transaction is in a block certified by its pod, and
    /// returns the certified transaction as a JSON string. This covers the
    /// contents of the transaction only; use
    /// [`Runtime::prove_transaction_result`] for its status and output.
    ///
    /// The transaction must belong to the pod this applet runs on.
    pub fn prove_transaction(txn_id: String) -> Result<String, WeilError> {
        let raw_txn_id = get_length_prefixed_bytes_from_string(&txn_id, 0);
        // SAFETY: `raw_txn_id` is a live length-prefixed buffer
        // that outlives this synchronous host call; `prove_transaction` only reads it.
        let ptr = unsafe { prove_transaction(raw_txn_id.as_ptr() as _) };
        // SAFETY: `ptr` was just returned by the host import called above.
        match unsafe { read_bytes_from_memory(ptr) } {
            Ok(txn) => Ok(txn),
            Err(err) => Err(WeilError::InvalidWasmModuleError(format!(
                "Failed to prove transaction for txn_id '{}': {}",
                txn_id, err
            ))),
        }
    }

    /// Proves the status and output of the transaction against the state
    /// certified by its pod, and returns the result as a JSON string.
    ///
    /// The transaction must belong to the pod this applet runs on.
    pub fn prove_transaction_result(txn_id: String) -> Result<String, WeilError> {
        let raw_txn_id = get_length_prefixed_bytes_from_string(&txn_id, 0);
        // SAFETY: `raw_txn_id` is a live length-prefixed buffer
        // that outlives this synchronous host call; `prove_transaction_result` only reads it.
        let ptr = unsafe { prove_transaction_result(raw_txn_id.as_ptr() as _) };
        // SAFETY: `ptr` was just returned by the host import called above.
        match unsafe { read_bytes_from_memory(ptr) } {
            Ok(result) => Ok(result),
            Err(err) => Err(WeilError::InvalidWasmModuleError(format!(
                "Failed to prove transaction result for txn_id '{}': {}",
                txn_id, err
            ))),
        }
    }

    /// Proves every transaction recorded for the trace in `weilchain::weil`,
    /// along with its result. Returns a JSON string of the form
    /// `{ trace_id, transactions: [{ txn_id, transaction, result }] }`.
    ///
    /// Each listed transaction is proven, but the list itself is not certified,
    /// so this does not show that the trace is complete. A proven transaction
    /// may still have failed: check the status in its result.
    pub fn prove_trace(trace_id: String) -> Result<String, WeilError> {
        let raw_trace_id = get_length_prefixed_bytes_from_string(&trace_id, 0);
        // SAFETY: `raw_trace_id` is a live length-prefixed buffer
        // that outlives this synchronous host call; `prove_trace` only reads it.
        let ptr = unsafe { prove_trace(raw_trace_id.as_ptr() as _) };
        // SAFETY: `ptr` was just returned by the host import called above.
        match unsafe { read_bytes_from_memory(ptr) } {
            Ok(trace) => Ok(trace),
            Err(err) => Err(WeilError::InvalidWasmModuleError(format!(
                "Failed to prove trace for trace_id '{}': {}",
                trace_id, err
            ))),
        }
    }

    /// Returns the id of the pod that the wallet address `wallet_addr` belongs to.
    ///
    /// # Errors
    /// [`WeilError::InvalidWasmModuleError`] if the host cannot resolve the pod.
    pub fn get_pod_id_from_addr(wallet_addr: String) -> Result<String, WeilError> {
        let raw_wallet_addr = get_length_prefixed_bytes_from_string(&wallet_addr, 0);
        // SAFETY: `raw_wallet_addr` is a live length-prefixed buffer
        // that outlives this synchronous host call; `get_pod_id_from_address` only reads it.
        let ptr = unsafe { get_pod_id_from_address(raw_wallet_addr.as_ptr() as _) };
        // SAFETY: `ptr` was just returned by the host import called above.
        match unsafe { read_bytes_from_memory(ptr) } {
            Ok(addr) => Ok(addr),
            Err(err) => Err(WeilError::InvalidWasmModuleError(format!(
                "Failed to get pod id from address for wallet_addr '{}': {}",
                wallet_addr, err
            ))),
        }
    }

    /// Query transaction history for the current contract from the block indexer.
    /// Accepts filters (HashMap<String, String>), limit, and offset.
    /// Returns a JSON string with `{ transactions: [...], total_count: N }`.
    pub fn list_contract_transactions(
        filters: std::collections::HashMap<String, String>,
        limit: usize,
        offset: usize,
    ) -> Result<String, WeilError> {
        #[derive(Serialize)]
        struct Args {
            filters: std::collections::HashMap<String, String>,
            limit: usize,
            offset: usize,
        }
        let args = Args {
            filters,
            limit,
            offset,
        };
        let json_args =
            serde_json::to_string(&args).map_err(|err| WeilError::GenericError(err.to_string()))?;
        let raw_args = get_length_prefixed_bytes_from_string(&json_args, 0);
        // SAFETY: `raw_args` is a live length-prefixed buffer
        // that outlives this synchronous host call; `list_contract_transactions` only reads it.
        let ptr = unsafe { list_contract_transactions(raw_args.as_ptr() as _) };
        // SAFETY: `ptr` was just returned by the host import called above.
        unsafe { read_bytes_from_memory(ptr) }
    }

    /// Aggregate transaction data for the current contract from the block indexer.
    /// The `range_days` parameter determines both the time window and the grouping bucket:
    ///   - <= 14 days → group by day
    ///   - <= 90 days → group by week
    ///   - > 90 days  → group by month
    ///     > Returns a JSON string with aggregated data points.
    pub fn aggregate_contract_transactions(
        filters: std::collections::HashMap<String, String>,
        range_days: u32,
        value_field: String,
    ) -> Result<String, WeilError> {
        #[derive(Serialize)]
        struct Args {
            filters: std::collections::HashMap<String, String>,
            range_days: u32,
            value_field: String,
        }
        let args = Args {
            filters,
            range_days,
            value_field,
        };
        let json_args =
            serde_json::to_string(&args).map_err(|err| WeilError::GenericError(err.to_string()))?;
        let raw_args = get_length_prefixed_bytes_from_string(&json_args, 0);
        // SAFETY: `raw_args` is a live length-prefixed buffer
        // that outlives this synchronous host call; `aggregate_contract_transactions` only reads it.
        let ptr = unsafe { aggregate_contract_transactions(raw_args.as_ptr() as _) };
        // SAFETY: `ptr` was just returned by the host import called above.
        unsafe { read_bytes_from_memory(ptr) }
    }

    /// Run a future to completion on a local single-threaded executor and return its output.
    pub fn spawn_task<T>(task: impl Future<Output = T>) -> T {
        let ex = LocalExecutor::new();
        let task = ex.spawn(task);
        block_on(ex.run(task))
    }

    /// Helper to set only a result value (no state) from a contract method.
    ///
    /// Converts `Ok(val)` into `Ok(WeilValue::<(), T>)` and passes to the host.
    pub fn set_result<T: Serialize>(result: Result<T, WeilError>) {
        let result = match result {
            Ok(val) => Ok(WeilValue::<(), T>::new_with_ok_value(val)),
            Err(err) => Err(err),
        };

        Runtime::set_state_and_result(result);
    }

    /// Set both (optional) state and result for a contract method.
    ///
    /// Serializes to [`StateResultValue`] and sends to the host runtime.
    pub fn set_state_and_result<T: Serialize, U: Serialize>(
        result: Result<WeilValue<T, U>, WeilError>,
    ) {
        let result = result.and_then(|val| val.try_raw());

        let raw_result = get_length_prefixed_bytes_from_result(result);
        // SAFETY: `raw_result` is a valid length-prefixed buffer; host consumes it synchronously.
        unsafe { set_state_and_result(raw_result.as_ptr() as _) };
    }

    /// Returns a randomly generated UUID v4 string.
    pub fn uuid() -> String {
        // SAFETY: `uuid` returns a pointer to a UTF-8 string; host does not signal errors here.
        let ptr = unsafe { uuid() };
        // SAFETY: `ptr` was just returned by the host import called above.
        unsafe { host_value("a uuid", ptr) }
    }

    /// Returns a randomly generated UUID v4 string with hyphens.
    pub fn uuid_raw() -> String {
        // SAFETY: `uuid_raw` returns a pointer to a UTF-8 string; host does not signal errors here.
        let ptr = unsafe { uuid_raw() };
        // SAFETY: `ptr` was just returned by the host import called above.
        unsafe { host_value("a uuid", ptr) }
    }

    /// Submits an attestation of `claim_data` for `wallet_addr` in `org`, tied to
    /// transaction `txn_id`, with `webhook` passed along to the host.
    ///
    /// # Errors
    /// If the host reports a failure.
    pub fn attest(
        org: String,
        wallet_addr: String,
        txn_id: String,
        claim_data: String,
        webhook: String,
    ) -> Result<(), anyhow::Error> {
        let serialized_org = get_length_prefixed_bytes_from_string(&org, 0);
        let serialized_wallet_addr = get_length_prefixed_bytes_from_string(&wallet_addr, 0);
        let serialized_txn_id = get_length_prefixed_bytes_from_string(&txn_id, 0);
        let serialized_claim_data = get_length_prefixed_bytes_from_string(&claim_data, 0);
        let serialized_webhook = get_length_prefixed_bytes_from_string(&webhook, 0);

        // SAFETY: `serialized_org`, `serialized_wallet_addr`, `serialized_txn_id`, `serialized_claim_data`, `serialized_webhook` are live length-prefixed buffers
        // that outlive this synchronous host call; `attest` only reads them.
        let result_ptr = unsafe {
            attest(
                serialized_org.as_ptr() as _,
                serialized_wallet_addr.as_ptr() as _,
                serialized_txn_id.as_ptr() as _,
                serialized_claim_data.as_ptr() as _,
                serialized_webhook.as_ptr() as _,
            )
        };

        // SAFETY: `result_ptr` was just returned by the host import called above.
        let _ = unsafe { read_bytes_from_memory(result_ptr) }?;

        Ok(())
    }

    // Audit logs the entry in block-explorer
    // Parameters:
    // - `mcp_server_name`: Name of the MCP server to which the audit log
    //   will be sent
    // - `task_id`: Unique identifier for the task being audited
    // - `applet_address`: Address of the applet being audited
    // - `applet_method`: Method of the applet being audited
    // - `request`: JSON string representing the log being audited
    // - `wallet_addr`: Wallet address associated with the audit log entry
    /// Records an audit log entry for an applet method call.
    ///
    /// # Errors
    /// If the host reports a failure.
    pub fn audit(
        mcp_server_name: String,
        task_id: String,
        applet_address: String,
        applet_method: String,
        request: String,
        wallet_addr: String,
    ) -> Result<(), anyhow::Error> {
        #[derive(Serialize)]
        struct AuditParams {
            mcp_server_name: String,
            task_id: String,
            applet_address: String,
            applet_method: String,
            request: String,
            wallet_addr: String,
        }

        let audit_params = AuditParams {
            mcp_server_name,
            task_id,
            applet_address,
            applet_method,
            request,
            wallet_addr,
        };

        let result_ptr =
            // SAFETY: the temporary length-prefixed buffer lives until the end of
            // this statement, i.e. for the whole synchronous `audit` call, which only reads it.
            unsafe { audit(get_length_prefixed_bytes_from_result(Ok(audit_params)).as_ptr() as _) };

        // SAFETY: `result_ptr` was just returned by the host import called above.
        let _ = unsafe { read_bytes_from_memory(result_ptr) }?;

        Ok(())
    }
}
