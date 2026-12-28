# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the crate adheres
to [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.0]

First release. `wadk` combines the `weil-rs`, `weil-macros`,
`weil-contracts` and `weil-wallet` 0.1.1 crates into one crate; their history
is in the
[repository](https://github.com/weilliptic-public/wadk/tree/main/adk/rust).

### Changed
- `weil_rs::…` is now `wadk::…`, `weil_macros::…` is `wadk::macros::…`,
  `weil_contracts::…` is `wadk::contracts::…` and `weil_wallet::…` is
  `wadk::wallet::…`.
- The wallet client is behind the `wallet` feature, so applets built for
  wasm32 do not pull in `tokio`, `reqwest` or `k256`.
- The proc macros live in `wadk-macros`, used only through `wadk::macros`.
