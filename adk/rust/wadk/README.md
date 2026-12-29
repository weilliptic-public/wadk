# wadk

[![crates.io](https://img.shields.io/crates/v/wadk.svg)](https://crates.io/crates/wadk)
[![docs.rs](https://img.shields.io/docsrs/wadk)](https://docs.rs/wadk)
[![license](https://img.shields.io/crates/l/wadk.svg)](https://github.com/weilliptic-public/wadk/blob/main/adk/rust/wadk/LICENSE)

The Rust SDK for **WeilChain**. One crate for both sides:

- **Applets**: programs compiled to `wasm32-unknown-unknown` and
  executed by the WeilChain runtime.
- **Clients** (feature `wallet`): load a `wallet.wc` file, sign transactions
  with secp256k1, and call applets through the Sentinel gateway, with optional
  streaming responses.

## Writing an applet

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
wadk = "0.1"
serde = { version = "1", features = ["derive"] }
```

```rust
use serde::{Deserialize, Serialize};
use wadk::macros::{applet, constructor, mutate, query, WeilType};
use wadk::runtime::Runtime;

#[derive(Serialize, Deserialize, WeilType)]
pub struct Counter {
    count: u64,
    owner: String,
}

#[applet]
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

A complete version lives in [`examples/counter.rs`](https://github.com/weilliptic-public/wadk/blob/main/adk/rust/wadk/examples/counter.rs).

## Calling applets from a client

```toml
[dependencies]
wadk = { version = "0.1", features = ["wallet"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust,no_run
use wadk::wallet::{applet::AppletId, WeilClient};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let client = WeilClient::from_wallet_file("wallet.wc", None)?;
    let counter = AppletId::new("<applet id>".to_string())?;

    let result = client
        .execute(counter, "increment".into(), r#"{"by": 1}"#.into(), None, None)
        .await?;
    println!("{:?}", result);
    Ok(())
}
```

- `WeilClient` is cheap to clone and safe to share across tasks; submissions
  are bounded by a concurrency limit (default 64).
- Switch the signing account at runtime with `WeilClient::set_account`.
- Agent identities sign remotely: `WeilClient::from_identity` +
  `execute_remotely`.
- Certificates are verified by default. For a local gateway with a
  self-signed certificate only, opt out with
  `client.danger_accept_invalid_certs(true)?`.

## What's inside

| Module | Purpose |
|---|---|
| `macros` | `#[applet]`, `#[query]`, `#[mutate]`, `#[constructor]`, `#[xpod]`, `#[callback]`, `#[event]`, `#[secured_*]`, `#[tenancy_*]`, `#[derive(WeilType)]` |
| `runtime` | `Runtime`: caller, block info, cross-applet calls, logging |
| `collections` | Persistent `WeilMap`, `WeilVec`, `WeilSet`, tries and chunked memory |
| `traits` | `WeilType`, the bound for anything stored in applet state |
| `errors` | `WeilError`, the error type returned to callers |
| `weil_applets` | Reference fungible / non-fungible tokens and WRC-734 key management |
| `http`, `idempod` | HTTP outcalls |
| `ledger`, `event`, `config`, `secured` | Platform ledger, events, secrets, authorization types |
| `ai`, `webserver` | Agent helpers; serving static assets from applet state |
| `wallet` | Native client for calling applets (feature `wallet`) |

## Migrating from 0.1

Contract names became "applet" names. Deployed applets, signed
transactions and error payloads are unaffected.

| 0.1 | Now |
|---|---|
| `#[smart_contract]` | `#[applet]` |
| `wadk::contracts` | `wadk::weil_applets` |
| `Runtime::contract_id`, `contract_id_for_name` | `Runtime::applet_id`, `applet_id_for_name` |
| `Runtime::call_contract`, `call_xpod_contract` | `Runtime::call_applet`, `call_xpod_applet` |
| `Runtime::list_contract_transactions`, `aggregate_contract_transactions` | `Runtime::list_applet_transactions`, `aggregate_applet_transactions` |
| `errors::ContractCallError`, `contract_id()` | `errors::AppletCallError`, `applet_id()` |
| `WeilError::ContractMethodExecutionError` | `WeilError::AppletMethodExecutionError` |
| `WeilError::InvalidCrossContractCallError` | `WeilError::InvalidCrossAppletCallError` |
| `WeilError::CrossContractCallResultDeserializationError` | `WeilError::CrossAppletCallResultDeserializationError` |
| `wallet::contract::ContractId` | `wallet::applet::AppletId` |
| `wallet::errors::InvalidContractIdError` | `wallet::errors::InvalidAppletIdError` |
| `WeilContractClient`, `WeilClient::to_contract_client` | `WeilAppletClient`, `WeilClient::to_applet_client` |

The `claim`, `crm`, `datadog`, `db`, `mcp`, `s3` and `sqs` modules were removed.

## Migrating from the `weil-*` crates

`wadk` replaces `weil-rs`, `weil-macros`, `weil-contracts` and `weil-wallet`,
and the applet helpers from `wadk-utils`.
Replace those dependencies with `wadk` (add `features = ["wallet"]` where
`weil-wallet` was used) and rename the paths:

| Before | After |
|---|---|
| `weil_rs::…` | `wadk::…` |
| `weil_macros::…` | `wadk::macros::…` |
| `weil_contracts::…` | `wadk::weil_applets::…` |
| `weil_wallet::…` | `wadk::wallet::…` |
| `wadk_utils::basicutils::…` | `wadk::basicutils::…` |
| `wadk_utils::mcp::common::cleanse_input_string` | `wadk::utils::cleanse_input_string` |

## Target and MSRV

Everything except `wallet` targets `wasm32-unknown-unknown`; its host
functions are provided by the WeilChain VM. `wallet` is for native targets.
Minimum supported Rust version: **1.89**.

## License

MIT
