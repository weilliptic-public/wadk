# weil-macros

Procedural macros for [`weil-rs`](https://crates.io/crates/weil-rs), the
WeilChain applet SDK: `#[smart_contract]`, `#[query]`, `#[mutate]`,
`#[constructor]`, `#[xpod]`, `#[callback]`, `#[event]`, `#[secured_user]`,
`#[secured_admin]`, `#[tenancy_user]`, `#[tenancy_admin]` and
`#[derive(WeilType)]`.

The generated code refers to `weil_rs` (and `weil_contracts` for the secured
macros), so use this crate together with `weil-rs`. See the
[`weil-rs` README](https://crates.io/crates/weil-rs) for a full example.

`weil-macros` is versioned in lockstep with `weil-rs`; always use the same
version of both.

## License

MIT
