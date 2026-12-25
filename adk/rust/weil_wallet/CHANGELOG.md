# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the crate adheres
to [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.1]

No changes; released to keep versions in step.

## [0.1.0]

First release on crates.io.

### Added
- `WeilClient::with_sentinel_host` selects a local, staging or test Sentinel
  for clients built from a `Wallet` or wallet file (previously always the
  production `SENTINEL_HOST`).
- `FlowRegistryClient::from_client` builds a flow registry client that
  shares an existing `WeilClient`'s wallet and settings.

### Changed
- Signing uses `k256` instead of the unmaintained `libsecp256k1`
  (RUSTSEC-2025-0161). Signatures and public keys are byte-identical to
  before (RFC 6979, low-S), which a known-answer test enforces. Key types in
  the API are now `k256::ecdsa::{SigningKey, VerifyingKey}`, re-exported as
  `weil_wallet::k256`; secret keys are wiped from memory when dropped.
- `ByteStream` now yields `Result<Vec<u8>, StreamError>`: a transport error
  part-way through a streaming response is reported (once, then the stream
  ends) instead of looking like a normal end of stream. `ByteStream` is also
  `Send`, so it can be held across `.await` in spawned tasks.
- `Account::get_secret_key` returns `anyhow::Result<&SigningKey>` instead of
  panicking for public-only (agent identity) accounts.
- HTTP connections to the gateway time out after 30 seconds
  (`constants::CONNECT_TIMEOUT`); previously a stalled connection hung forever.
- TLS certificates are now verified by default. Use
  `WeilClient::danger_accept_invalid_certs(true)` for self-signed development
  gateways.
- `ContractId::new` / `FromStr` now validate the id (unpadded lowercase base32
  of 36 bytes) instead of accepting any string.
- `Account::sign` returns an error for public-only (agent identity) accounts
  instead of panicking.
- OpenSSL is no longer required; SHA-256 uses the pure-Rust `sha2` crate.

- `transaction::TransactionStatus` is `#[non_exhaustive]`.

### Security
- Secret keys are wiped from memory when an `Account` is dropped (best effort,
  see `libsecp256k1::SecretKey::clear`), as are the wallet-file contents,
  `xprv` and external secret keys after loading.
- `Debug` for `Wallet`, `Account` and `WeilClient` never prints key material or
  header values.

### Fixed
- `audit`, `persist_receipt_for_commit`, `get_receipt_for_commit`,
  `persist_receipt_in_s3`, `index_prompt_in_bigquery` and
  `batch_index_prompts` return an error when the transaction failed or the
  applet returned `Err`; previously they reported success.
- `ContractId` deserialization validates the id, like `ContractId::new`.
- A poisoned wallet lock no longer turns every later call into a panic.
- Request-building and serialization failures are returned as errors instead
  of panicking.
- A custom Sentinel host passed to `WeilClient::from_identity` is now used for
  every request, not only some of them.
- `Debug` output for `Account` no longer includes the secret key.
