# Releasing the Rust crates

The workspace publishes four crates, always at the **same version**:

| Crate | Path | Purpose |
|---|---|---|
| `weil-macros` | `weil_rs/weil_macros` | Proc macros (internal to `weil-rs`) |
| `weil-rs` | `weil_rs` | Applet SDK (`wasm32-unknown-unknown`) |
| `weil-contracts` | `weil_rs/weil_contracts` | Reference contracts |
| `weil-wallet` | `weil_wallet` | Native client / wallet |

The version lives once, in `[workspace.package]` of `adk/rust/Cargo.toml`,
together with the internal dependency versions in `[workspace.dependencies]`.
`weil-macros` is pinned exactly (`=x.y.z`) because its generated code relies
on `weil-rs` internals.

## Versioning

Semantic Versioning. While on `0.x`, a minor bump (`0.1` to `0.2`) is a
breaking change and a patch bump is compatible. Anything under
`weil_rs::__private` or marked `#[doc(hidden)]` is not public API.

## Steps

1. Make sure CI is green on `main`.
2. Bump `version` in `[workspace.package]` and the three internal entries in
   `[workspace.dependencies]` (keep the `=` on `weil-macros`).
3. Move the `[Unreleased]` notes in `weil_rs/CHANGELOG.md` and
   `weil_wallet/CHANGELOG.md` under the new version.
4. Check everything packages and builds from the packaged sources:
   ```sh
   cd adk/rust
   cargo package --workspace
   ```
5. Merge the release PR, then publish in dependency order:
   ```sh
   cargo publish -p weil-macros
   cargo publish -p weil-rs
   cargo publish -p weil-contracts
   cargo publish -p weil-wallet
   ```
6. Tag the release commit `rust-vX.Y.Z` and push the tag.

## Access

- Crate owners should include a GitHub team (e.g.
  `cargo owner --add github:weilliptic-public:<team>`), so publishing does not
  depend on one person.
- Prefer crates.io Trusted Publishing from GitHub Actions over long-lived API
  tokens.

## Yanking

Yank (`cargo yank -p <crate> --version X.Y.Z`) only for releases that are
broken or unsafe, and publish a fixed patch release at the same time.
