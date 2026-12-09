# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the crate adheres
to [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.0]

First release on crates.io.

### Changed
- TLS certificates are now verified by default. Use
  `WeilClient::danger_accept_invalid_certs(true)` for self-signed development
  gateways.
- `ContractId::new` / `FromStr` now validate the id (unpadded lowercase base32
  of 36 bytes) instead of accepting any string.
- `Account::sign` returns an error for public-only (agent identity) accounts
  instead of panicking.
- OpenSSL is no longer required; SHA-256 uses the pure-Rust `sha2` crate.

### Fixed
- A custom Sentinel host passed to `WeilClient::from_identity` is now used for
  every request, not only some of them.
- `Debug` output for `Account` no longer includes the secret key.
