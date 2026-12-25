# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the crate adheres
to [Semantic Versioning](https://semver.org/).

`weil-macros` is released in lockstep with `weil-rs`; see the
[`weil-rs` changelog](https://github.com/weilliptic-public/wadk/blob/main/adk/rust/weil_rs/CHANGELOG.md)
for changes to the code these macros generate.

## [Unreleased]

## [0.1.1]

No changes; released to keep versions in step.

## [0.1.0]

First release on crates.io.

### Added
- `#[smart_contract]`, `#[query]`, `#[mutate]`, `#[constructor]`, `#[xpod]`,
  `#[callback]`, `#[event]`, `#[secured_user]`, `#[secured_admin]`,
  `#[tenancy_user]`, `#[tenancy_admin]` and `#[derive(WeilType)]`.
