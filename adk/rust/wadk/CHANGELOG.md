# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the crate adheres
to [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.2.0]

`wadk` brings the runtime, the macros, the token and key-management helpers
and the wallet client together into one SDK for writing applets and calling
them from native clients.

### Added
- The applet macros in `wadk::macros`: `#[applet]`, `#[query]`, `#[mutate]`,
  `#[constructor]`, `#[xpod]`, `#[callback]`, `#[event]`, `#[secured_*]`,
  `#[tenancy_*]` and `#[derive(WeilType)]`.
- `wadk::weil_applets`: reference fungible and non-fungible tokens and
  WRC-734 key management.
- The native client in `wadk::wallet`, behind the `wallet` feature, so
  applets built for wasm32 don't pull in `tokio`, `reqwest` or `k256`.
- The applet helpers previously in `wadk-utils`: `basicutils`, `idempod`,
  `utils::cleanse_input_string` and the JSON-RPC types.
