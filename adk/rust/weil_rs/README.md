# weil-rs

[![crates.io](https://img.shields.io/crates/v/weil-rs.svg)](https://crates.io/crates/weil-rs)
[![docs.rs](https://img.shields.io/docsrs/weil-rs)](https://docs.rs/weil-rs)
[![license](https://img.shields.io/crates/l/weil-rs.svg)](https://github.com/weilliptic-public/wadk/blob/main/adk/rust/weil_rs/LICENSE)

The Rust SDK for writing **WeilChain applets**: smart contracts compiled to
`wasm32-unknown-unknown` and executed by the WeilChain runtime.

## Install

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
weil-rs = "0.1"
weil-macros = "0.1"
serde = { version = "1", features = ["derive"] }
```

Add `weil-contracts = "0.1"` if you use the token / key-management contracts or
the `#[secured_user]` / `#[secured_admin]` / `#[tenancy_*]` macros.

## Quickstart

```rust
use serde::{Deserialize, Serialize};
use weil_macros::{constructor, mutate, query, smart_contract, WeilType};
use weil_rs::runtime::Runtime;

#[derive(Serialize, Deserialize, WeilType)]
pub struct Counter {
    count: u64,
    owner: String,
}

#[smart_contract]
impl Counter {
    #[constructor]
    pub fn new(start: u64) -> Result<Self, String> {
        Ok(Counter { count: start, owner: Runtime::sender() })
    }

    #[query]
    pub fn get(&self) -> u64 {
        self.count
    }

    #[mutate]
    pub fn increment(&mut self, by: u64) -> Result<u64, String> {
        self.count = self.count.checked_add(by).ok_or("counter overflow")?;
        Ok(self.count)
    }
}
```

Build the applet and deploy the resulting `.wasm` with the Weil CLI:

```sh
cargo build --target wasm32-unknown-unknown --release
```

A complete version lives in [`examples/counter.rs`](https://github.com/weilliptic-public/wadk/blob/main/adk/rust/weil_rs/examples/counter.rs).

## What's inside

| Module | Purpose |
|---|---|
| `runtime` | `Runtime`: caller, block info, cross-applet calls, logging |
| `collections` | Persistent `WeilMap`, `WeilVec`, `WeilSet`, tries and chunked memory |
| `traits` | `WeilType`, the bound for anything stored in applet state |
| `errors` | `WeilError`, the error type returned to callers |
| `http`, `idempod` | HTTP outcalls |
| `ledger`, `event`, `db`, `config`, `secured` | Platform ledgers, events, DB outcalls, secrets, authorization types |
| `s3`, `sqs`, `mcp`, `crm`, `datadog` | Clients for external services |
| `ai`, `webserver` | Agent helpers; serving static assets from applet state |

## Target and MSRV

`weil-rs` targets `wasm32-unknown-unknown` only; its host functions are
provided by the WeilChain VM. Minimum supported Rust version: **1.89**.

## Related crates

- [`weil-macros`](https://crates.io/crates/weil-macros): the applet macros.
- [`weil-contracts`](https://crates.io/crates/weil-contracts): reference contracts.
- [`weil-wallet`](https://crates.io/crates/weil-wallet): the off-chain client for calling applets.

## License

MIT
