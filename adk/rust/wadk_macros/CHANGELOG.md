# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the crate adheres
to [Semantic Versioning](https://semver.org/).

`wadk-macros` is released in lockstep with `wadk`; see the
[`wadk` changelog](https://github.com/weilliptic-public/wadk/blob/main/adk/rust/wadk/CHANGELOG.md)
for changes to the code these macros generate.

## [Unreleased]

## [0.2.0]

### Changed
- Applets use `#[applet]` on the `impl` block that defines their exported
  methods.

## [0.1.2]

No changes; released together with `wadk` 0.1.2.

## [0.1.0]

First release, replacing `weil-macros`. The generated code refers to `::wadk`.
