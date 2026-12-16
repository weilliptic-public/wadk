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

Releases are published by the
[`release-rust.yml`](../../.github/workflows/release-rust.yml) workflow when a
`rust-vX.Y.Z` tag is pushed. Do not run `cargo publish` by hand, except for the
one-time first publish below.

## Versioning

Semantic Versioning. While on `0.x`, a minor bump (`0.1` to `0.2`) is a
breaking change and a patch bump is compatible. Anything under
`weil_rs::__private` or marked `#[doc(hidden)]` is not public API.

## Steps

1. Make sure CI is green on `main`.
2. Bump `version` in `[workspace.package]` and the three internal entries in
   `[workspace.dependencies]` (keep the `=` on `weil-macros`).
3. Move the `[Unreleased]` notes in each crate's `CHANGELOG.md` under the new
   version:
   `weil_rs/CHANGELOG.md`, `weil_rs/weil_macros/CHANGELOG.md`,
   `weil_rs/weil_contracts/CHANGELOG.md`, `weil_wallet/CHANGELOG.md`.
4. Check everything packages and builds from the packaged sources:
   ```sh
   cd adk/rust
   cargo package --locked --workspace
   cargo deny check
   ```
5. Open a release PR (`release: rust X.Y.Z`), get it reviewed and merged.
6. Tag the merge commit and push the tag:
   ```sh
   git tag -s rust-vX.Y.Z -m "rust vX.Y.Z"
   git push origin rust-vX.Y.Z
   ```
   The workflow checks that the tag matches the workspace version, runs the
   tests and publishes `weil-macros` → `weil-rs` → `weil-contracts` →
   `weil-wallet` with crates.io Trusted Publishing.
7. Create a GitHub Release for the tag with the changelog sections as notes.

To rehearse without publishing: *Actions → Release Rust crates → Run
workflow* with dry-run on. Only `weil-macros` can be fully verified that way,
because the other crates need the earlier ones to be on crates.io already.

## First publish (0.1.0, one time)

crates.io can only set up Trusted Publishing for a crate that already
exists, so the very first release is published by hand with an API token:

1. Create a crates.io API token with the `publish-new` and `publish-update`
   scopes, limited to the four crate names, and `cargo login` with it.
2. From the tagged commit, publish in dependency order:
   ```sh
   cd adk/rust
   cargo publish --locked -p weil-macros
   cargo publish --locked -p weil-rs
   cargo publish --locked -p weil-contracts
   cargo publish --locked -p weil-wallet
   ```
3. For each crate, add a GitHub team as owner
   (`cargo owner --add github:weilliptic-public:<team> <crate>`) and configure
   *Settings → Trusted Publishing*: repository `weilliptic-public/wadk`,
   workflow `release-rust.yml`, environment `crates-io`.
4. Revoke the API token.

The `rust-v0.1.0` tag push will also start the release workflow. Reject its
`crates-io` environment approval (or cancel the run), since 0.1.0 is already
published. Every later release goes through the workflow.

## Access

- Crate owners include a GitHub team, so publishing does not depend on one
  person.
- Publishing uses crates.io Trusted Publishing from GitHub Actions; there is
  no long-lived API token in the repository.

## Yanking

Yank (`cargo yank -p <crate> --version X.Y.Z`) only for releases that are
broken or unsafe, and publish a fixed patch release at the same time.
