# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the crate adheres
to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Changed
- **Breaking:** the SDK says "applet" everywhere. `#[smart_contract]` is now
  `#[applet]`, `wadk::contracts` is `wadk::weil_applets`, and the `contract`
  names in `runtime`, `errors` and `wallet` are `applet` names. The README has
  the full table. Host imports, signed transactions and serialized errors keep
  their existing names, so deployed applets and nodes are unaffected.

### Removed
- **Breaking:** the `claim`, `crm`, `datadog`, `db`, `mcp`, `s3` and `sqs`
  modules.

## [0.1.2]

### Fixed
- The documentation builds on docs.rs again. It is now built for the host with
  every feature on, because `wallet` does not compile for wasm32.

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
- The applet helpers from `wadk-utils` are part of `wadk`, so applets need no
  other SDK dependency: `basicutils::subgroup_key` and `claim::AttestInfo` are
  new, and `wadk_utils::mcp::common::cleanse_input_string` is
  `wadk::utils::cleanse_input_string`.
