# weil-wallet

[![crates.io](https://img.shields.io/crates/v/weil-wallet.svg)](https://crates.io/crates/weil-wallet)
[![docs.rs](https://img.shields.io/docsrs/weil-wallet)](https://docs.rs/weil-wallet)
[![license](https://img.shields.io/crates/l/weil-wallet.svg)](https://github.com/weilliptic-public/wadk/blob/main/adk/rust/weil_wallet/LICENSE)

Wallet and client SDK for calling **WeilChain applets** from native Rust: load a
`wallet.wc` file, sign transactions with secp256k1, and submit them through the
Sentinel gateway, with optional streaming responses.

## Install

```toml
[dependencies]
weil-wallet = "0.1"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

## Quickstart

```rust,no_run
use weil_wallet::{contract::ContractId, WeilClient};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let client = WeilClient::from_wallet_file("wallet.wc", None)?;
    let counter = ContractId::new("<contract id>".to_string())?;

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

## TLS

Certificates are verified by default. For a local gateway with a self-signed
certificate only, opt out explicitly with
`client.danger_accept_invalid_certs(true)?`.

## MSRV

Rust **1.89**.

## License

MIT
