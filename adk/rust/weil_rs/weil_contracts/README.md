# weil-contracts

Reference contract building blocks for WeilChain applets, built on
[`weil-rs`](https://crates.io/crates/weil-rs):

- `fungible`: a fungible-token ledger.
- `non_fungible`: a non-fungible-token registry.
- `key_management`: WRC-734-style key/purpose management (`KeyManager`).

Applets using the `#[secured_user]`, `#[secured_admin]`, `#[tenancy_user]` or
`#[tenancy_admin]` macros must also depend on this crate.

```toml
[dependencies]
weil-rs = "0.1"
weil-macros = "0.1"
weil-contracts = "0.1"
```

Like `weil-rs`, this crate targets `wasm32-unknown-unknown`.

## License

MIT
