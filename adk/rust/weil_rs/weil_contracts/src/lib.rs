//! Reference WeilChain contracts built on `weil-rs`: a Ledger-backed fungible
//! token ([`fungible`]), a non-fungible token collection ([`non_fungible`]) and
//! WRC-734-style key management ([`key_management`]), which the `#[secured_*]`
//! macros in `weil-macros` also rely on.
#![forbid(unsafe_code)]
pub mod fungible;
pub mod key_management;
pub mod non_fungible;
