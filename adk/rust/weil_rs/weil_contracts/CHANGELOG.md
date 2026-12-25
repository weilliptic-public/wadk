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
- `fungible`: a Ledger-backed fungible token.
- `non_fungible`: a Ledger-backed non-fungible token collection.
- `key_management`: WRC-734-style key and purpose management (`KeyManager`).

### Fixed
- `NonFungibleToken::mint` now rejects invalid token ids, like every other
  method does. A token id must be 1 to 255 bytes long and must not contain `$`
  or control characters. Before this, minting the empty id collided with the
  "approve for all" allowance entry, and an id containing `$` could alias
  another owner's allowance key.
