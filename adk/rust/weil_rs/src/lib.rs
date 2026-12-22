//! # weil-rs
//!
//! The Rust SDK for writing **WeilChain applets**: smart contracts compiled to
//! `wasm32-unknown-unknown` and executed by the WeilChain runtime.
//!
//! An applet is a Rust struct holding its state plus an `impl` block annotated
//! with `#[smart_contract]`. Every method marked `#[query]` or `#[mutate]`
//! becomes an exported WASM entry point; argument decoding, state
//! loading/persisting and error propagation are generated for you by the
//! macros in [`weil-macros`](https://docs.rs/weil-macros).
//!
//! ```ignore
//! use serde::{Deserialize, Serialize};
//! use weil_macros::{mutate, query, smart_contract, WeilType};
//!
//! #[derive(Default, Serialize, Deserialize, WeilType)]
//! pub struct Counter {
//!     count: u64,
//! }
//!
//! #[smart_contract]
//! impl Counter {
//!     #[query]
//!     pub fn get(&self) -> u64 {
//!         self.count
//!     }
//!
//!     #[mutate]
//!     pub fn increment(&mut self, by: u64) -> Result<u64, String> {
//!         self.count = self.count.checked_add(by).ok_or("overflow")?;
//!         Ok(self.count)
//!     }
//! }
//! ```
//!
//! Applets are built with `cargo build --target wasm32-unknown-unknown --release`
//! and deployed with the Weil CLI. This crate only targets
//! `wasm32-unknown-unknown`: its host functions are provided by the WeilChain VM.
//!
//! ## Modules
//!
//! | Module | Purpose |
//! |---|---|
//! | [`runtime`] | [`Runtime`](runtime::Runtime): caller, block info, cross-applet calls, logging |
//! | [`collections`] | Persistent `WeilMap`, `WeilVec`, `WeilSet`, tries and chunked memory |
//! | [`traits`] | [`WeilType`](traits::WeilType), the bound for anything stored in state |
//! | [`errors`] | [`WeilError`](errors::WeilError), the error type returned to callers |
//! | [`secured`] | Types used by the `#[secured_*]` / `#[tenancy_*]` authorization macros |
//! | [`http`], [`idempod`] | HTTP outcalls from an applet |
//! | [`ledger`], [`event`], [`db`], [`config`] | Platform ledgers, events, DB outcalls, secrets |
//! | [`s3`], [`sqs`], [`mcp`], [`crm`], [`datadog`] | Clients for external services |
//! | [`ai`] | Agent and flow-registry helpers |
//! | [`webserver`] | Serving static web assets from applet state |
//!
//! ## Related crates
//!
//! - [`weil-macros`](https://docs.rs/weil-macros): the attribute and derive macros.
//! - [`weil-contracts`](https://docs.rs/weil-contracts): reference token and
//!   key-management contracts; also required by the `#[secured_*]` macros.
//! - [`weil-wallet`](https://docs.rs/weil-wallet): the off-chain client for
//!   calling applets.

/// Agent and flow-registry helpers.
pub mod ai;
/// Validation helpers for collection keys.
pub mod basicutils;
/// Persistent `WeilMap`, `WeilVec`, `WeilSet`, tries and chunked memory.
pub mod collections;
pub mod config;
/// Salesforce CRM client (CRUD, SOQL queries, describe) via host calls.
pub mod crm;
pub mod datadog;
pub mod db;
pub mod errors;
/// Event support for applets: the `emit!` macro and event defaults.
pub mod event;
/// HTTP outcalls from an applet.
pub mod http;
/// Request and response types for HTTP outcalls.
pub mod idempod;
pub mod ledger;
/// Wire types for the S3 and SQS clients.
pub mod mcp;
pub mod runtime;
/// Amazon S3-compatible object storage operations via host calls.
pub mod s3;
pub mod secured;
/// Amazon SQS operations via host calls.
pub mod sqs;
pub mod traits;
pub mod utils;
pub mod webserver;

/// Re-exports used by code that `weil-macros` generates. Not public API: no
/// semver guarantees apply to anything in here.
#[doc(hidden)]
pub mod __private {
    pub use serde;
    pub use serde_json;
}
