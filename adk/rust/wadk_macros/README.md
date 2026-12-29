# wadk-macros

Procedural macros for [`wadk`](https://crates.io/crates/wadk), the WeilChain
SDK: `#[smart_contract]`, `#[query]`, `#[mutate]`, `#[constructor]`, `#[xpod]`,
`#[callback]`, `#[event]`, `#[secured_user]`, `#[secured_admin]`,
`#[tenancy_user]`, `#[tenancy_admin]` and `#[derive(WeilType)]`.

Do not depend on this crate directly: use the macros through `wadk::macros`.
The generated code refers to `::wadk`, and `wadk-macros` is versioned in
lockstep with it.

## License

MIT
