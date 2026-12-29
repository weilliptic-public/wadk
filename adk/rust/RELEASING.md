# Releasing the Rust crates

The workspace publishes two crates, always at the **same version**:

| Crate | Path | Purpose |
|---|---|---|
| `wadk-macros` | `wadk_macros` | Proc macros (used through `wadk::macros`) |
| `wadk` | `wadk` | The SDK: applet modules (`wasm32-unknown-unknown`), reference contracts, and the native client (feature `wallet`) |

Proc macros must live in their own crate, which is why `wadk-macros` exists;
users only depend on `wadk`.

The version lives once, in `[workspace.package]` of `adk/rust/Cargo.toml`,
together with the `wadk-macros` version in `[workspace.dependencies]`.
`wadk-macros` is pinned exactly (`=x.y.z`) because its generated code relies
on `wadk` internals.

Releases are published by the
[`release-rust.yml`](../../.github/workflows/release-rust.yml) workflow when a
`rust-vX.Y.Z` tag is pushed. Do not run `cargo publish` by hand, except for the
one-time first publish below.

## Versioning

Semantic Versioning. While on `0.x`, a minor bump (`0.1` to `0.2`) is a
breaking change and a patch bump is compatible. Anything under
`wadk::__private` or marked `#[doc(hidden)]` is not public API.

## Steps

1. Make sure CI is green on `main`.
2. Bump `version` in `[workspace.package]` and the `wadk-macros` entry in
   `[workspace.dependencies]` (keep the `=`).
3. Move the `[Unreleased]` notes in each crate's `CHANGELOG.md` under the new
   version: `wadk/CHANGELOG.md`, `wadk_macros/CHANGELOG.md`.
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
   tests and publishes `wadk-macros` → `wadk` with crates.io Trusted
   Publishing.
7. Create a GitHub Release for the tag with the changelog sections as notes.

To rehearse without publishing: *Actions → Release Rust crates → Run
workflow* with dry-run on. Only `wadk-macros` can be fully verified that way,
because `wadk` needs it to be on crates.io already.

## First publish (0.1.0, one time)

crates.io can only set up Trusted Publishing for a crate that already
exists, so the very first release is published by hand with an API token:

1. Create a crates.io API token with the `publish-new` and `publish-update`
   scopes, limited to `wadk` and `wadk-macros`, and `cargo login` with it.
2. From the tagged commit, publish in dependency order:
   ```sh
   cd adk/rust
   cargo publish --locked -p wadk-macros
   cargo publish --locked -p wadk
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
