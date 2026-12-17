//! Procedural macros for [`weil-rs`](https://docs.rs/weil-rs), the WeilChain
//! applet SDK.
//!
//! The code these macros generate refers to `::weil_rs` (and, for
//! `#[secured_user]`/`#[secured_admin]`/`#[tenancy_*]`, `::weil_contracts`),
//! so an applet must depend on `weil-rs` (and `weil-contracts` when using the
//! secured macros) alongside this crate.
//!
//! | Macro | Applies to | Effect |
//! |---|---|---|
//! | `#[derive(WeilType)]` | state structs/enums | Marks a type as storable in applet state |
//! | `#[smart_contract]` | the applet's `impl` block | Generates the WASM exports for every annotated method |
//! | `#[constructor]` | an associated fn returning `Self` | Becomes the `init` export |
//! | `#[query]`, `#[query(stream)]`, `#[query(plottable)]` | `&self` methods | Read-only exports |
//! | `#[mutate]` | `&mut self` methods | State-changing exports |
//! | `#[xpod]`, `#[callback(fn)]` | `&mut self` methods | Cross-pod call and its callback |
//! | `#[secured_user(..)]`, `#[secured_admin(..)]` | methods | Org/group authorization fixed at compile time |
//! | `#[tenancy_user]`, `#[tenancy_admin]` | methods | Org/group authorization taken from call arguments |
//! | `#[event("publisher")]` | structs | A publishable event type plus a local `emit!` macro |
#![forbid(unsafe_code)]

extern crate proc_macro;
use contract::{
    impl_smart_contract_callback_macro, impl_smart_contract_constructor_macro,
    impl_smart_contract_macro, impl_smart_contract_mutate_macro, impl_smart_contract_query_macro,
    impl_smart_contract_xpod_macro,
};
use event::impl_event_macro;
use proc_macro::TokenStream;
use syn::{parse, parse_macro_input, DeriveInput, ImplItemFn, ItemImpl, ItemStruct, Meta};
use weil_type::impl_weil_type_derive;

use crate::contract::{
    impl_smart_contract_secured_macro, impl_smart_contract_tenancy_macro, QueryOpaqueKind,
    SecuredExpr, SecuredPurpose,
};

mod contract;
mod event;
mod weil_type;

/// Implements `weil_rs::traits::WeilType` for a struct or enum, checking at
/// compile time that every field type is itself a `WeilType`.
#[proc_macro_derive(WeilType)]
pub fn weil_type_derive(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    impl_weil_type_derive(input)
}

/// Turns the applet's `impl` block into WASM exports: one per method
/// annotated with `#[query]`, `#[mutate]`, `#[constructor]`, `#[xpod]` or
/// `#[callback]`, plus the allocator and method-kind exports the runtime needs.
/// Without a `#[constructor]`, `init` uses `Default::default()`.
#[proc_macro_attribute]
pub fn smart_contract(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let impl_smart_contract = match parse::<ItemImpl>(item) {
        Ok(syntax_tree) => syntax_tree,
        Err(err) => return proc_macro::TokenStream::from(err.to_compile_error()),
    };

    impl_smart_contract_macro(impl_smart_contract)
}

/// Marks a `&mut self` method as a state-changing export. Must be inside a
/// `#[smart_contract]` impl.
#[proc_macro_attribute]
pub fn mutate(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let smart_contract_mutate_method = match parse::<ImplItemFn>(item) {
        Ok(syntax_tree) => syntax_tree,
        Err(err) => return proc_macro::TokenStream::from(err.to_compile_error()),
    };

    impl_smart_contract_mutate_macro(smart_contract_mutate_method)
}

/// Marks a `&self` method as a read-only export. `#[query(stream)]` and
/// `#[query(plottable)]` are for methods returning a `ByteStream` or `Plottable`.
#[proc_macro_attribute]
pub fn query(attr: TokenStream, item: TokenStream) -> TokenStream {
    let smart_contract_query_method = match parse::<ImplItemFn>(item) {
        Ok(syntax_tree) => syntax_tree,
        Err(err) => return proc_macro::TokenStream::from(err.to_compile_error()),
    };

    let mut query_opaque_kind = QueryOpaqueKind::Ordinary;

    let query_parser = syn::meta::parser(|meta| {
        if meta.path.is_ident("stream") {
            query_opaque_kind = QueryOpaqueKind::Stream;

            return Ok(());
        } else if meta.path.is_ident("plottable") {
            query_opaque_kind = QueryOpaqueKind::Plottable;

            return Ok(());
        }

        Ok(())
    });

    parse_macro_input!(attr with query_parser);

    impl_smart_contract_query_macro(smart_contract_query_method, query_opaque_kind)
}

fn parse_secured_expr(attr: TokenStream) -> syn::Result<SecuredExpr> {
    if attr.is_empty() {
        return Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            "#[secured_user]/#[secured_admin] requires a literal group/subgroup expression, \
             e.g. #[secured_user(\"org.subgroup\")], or a boolean expression over several: \
             #[secured_user((\"org1.sub1\" | \"org2.sub2\") & !\"org3.sub3\")] — for \
             multi-tenant parameter mode use #[tenancy_user]/#[tenancy_admin] instead",
        ));
    }

    syn::parse::<SecuredExpr>(attr)
}

/// Metadata mode only: a compile-time boolean expression over literal
/// `"group.subgroup"` candidates, using `!` (not), `&` (and), `|` (or), and
/// parentheses. Precedence is the same as Rust's own `!`/`&&`/`||`: `!`
/// binds tightest, then `&`, then `|`, so `!x1 | x2 & x3` means
/// `(!x1) | (x2 & x3)`. Each literal is split on `.` —
/// last segment is `group`, the rest joined by `_` is `sub_group`; no `.`
/// means org-level. Fixed per decorator invocation, so different methods on
/// the same contract can each pin a different expression.
///
/// Evaluated short-circuit, left to right, exactly like the equivalent Rust
/// `&&`/`||` expression would be — a candidate on the losing side of an
/// already-decided `&&`/`||` is never even queried, so putting your cheapest
/// or most-likely-to-pass check first can save a cross-contract call.
///
/// `!"x"` means the caller does *not* hold the required purpose in `x` (for
/// `#[secured_admin]`, an Execution-only key in `x` still counts as "not").
/// A candidate that cannot be checked at all — missing Identity applet or
/// key manager, a failed call — is *unknown*, and `!` of unknown is still
/// unknown; access needs the whole expression to be definitely true. So a
/// broken lookup can never grant access through `!` (see
/// `weil_rs::secured::SecuredOutcome`). Note that a purely negative
/// expression such as `!"contractors.weil"` admits every caller outside that
/// group, including callers with no relation to the org at all — pair `!`
/// with a positive condition, e.g. `"engg.weil" & !"contractors.weil"`.
///
/// # Example
///
/// ```ignore
/// #[secured_admin(("engg.weil" | "finance.weil") & "legal.weil")]
/// async fn approve_cross_functional_spend(&mut self, ...) -> Result<(), String> { ... }
/// ```
///
/// Reads as "needs Management in `legal.weil`, *and* in at least one of
/// `engg.weil`/`finance.weil`" — neither side alone is enough:
///
/// | Caller holds Management in | `engg \| finance` | `legal` | Result |
/// |---|---|---|---|
/// | `engg.weil` only | true | false | Denied |
/// | `finance.weil` only | true | false | Denied |
/// | `legal.weil` only | false | true | Denied |
/// | `engg.weil` + `legal.weil` | true | true | Granted |
/// | `finance.weil` + `legal.weil` | true | true | Granted |
/// | all three | true | true | Granted |
/// | none | false | false | Denied |
///
/// For the multi-tenant case — one deployment serving many orgs, deciding
/// which on each call — use `#[tenancy_user]`/`#[tenancy_admin]` instead. The
/// two are separate mechanisms for separate situations, never combined on
/// one method.
///
/// Generated by `contract::impl_smart_contract_secured_macro`.
#[proc_macro_attribute]
pub fn secured_user(attr: TokenStream, item: TokenStream) -> TokenStream {
    let expr = match parse_secured_expr(attr) {
        Ok(expr) => expr,
        Err(err) => return proc_macro::TokenStream::from(err.to_compile_error()),
    };

    let smart_contract_method = match parse::<ImplItemFn>(item) {
        Ok(syntax_tree) => syntax_tree,
        Err(err) => return proc_macro::TokenStream::from(err.to_compile_error()),
    };

    impl_smart_contract_secured_macro(SecuredPurpose::Execution, expr, smart_contract_method)
}

/// Requires `Management` only. Same expression syntax as [`secured_user`]
/// (see its doc comment for the grammar and a worked example). See
/// `contract::impl_smart_contract_secured_macro`.
#[proc_macro_attribute]
pub fn secured_admin(attr: TokenStream, item: TokenStream) -> TokenStream {
    let expr = match parse_secured_expr(attr) {
        Ok(expr) => expr,
        Err(err) => return proc_macro::TokenStream::from(err.to_compile_error()),
    };

    let smart_contract_method = match parse::<ImplItemFn>(item) {
        Ok(syntax_tree) => syntax_tree,
        Err(err) => return proc_macro::TokenStream::from(err.to_compile_error()),
    };

    impl_smart_contract_secured_macro(SecuredPurpose::Management, expr, smart_contract_method)
}

fn check_no_tenancy_args(attr: TokenStream, name: &str) -> syn::Result<()> {
    if attr.is_empty() {
        Ok(())
    } else {
        Err(syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("#[{}] takes no arguments", name),
        ))
    }
}

/// Gates a method on the caller holding `Execution` or `Management` purpose,
/// resolving `group`/`sub_group` from this call's own `SecuredOrg`/
/// `SecuredSubgroup` parameters rather than a compile-time literal — the
/// multi-tenant case (e.g. `codensics`), one deployment serving every org,
/// deciding which on each call.
///
/// The parameter is never trusted alone: it must match the caller's own
/// `Runtime::org()` claim exactly, or the call is denied before any Identity
/// lookup happens — a caller can act as the org/subgroup they actually signed
/// for, never one they merely pass as an argument.
///
/// Mutually exclusive with `#[secured_user]`/`#[secured_admin]` — a method
/// uses one mechanism or the other, never both.
#[proc_macro_attribute]
pub fn tenancy_user(attr: TokenStream, item: TokenStream) -> TokenStream {
    if let Err(err) = check_no_tenancy_args(attr, "tenancy_user") {
        return proc_macro::TokenStream::from(err.to_compile_error());
    }

    let smart_contract_method = match parse::<ImplItemFn>(item) {
        Ok(syntax_tree) => syntax_tree,
        Err(err) => return proc_macro::TokenStream::from(err.to_compile_error()),
    };

    impl_smart_contract_tenancy_macro(SecuredPurpose::Execution, smart_contract_method)
}

/// Requires `Management` only. Same parameter-mode resolution and
/// cross-check as [`tenancy_user`], just a stricter purpose check.
#[proc_macro_attribute]
pub fn tenancy_admin(attr: TokenStream, item: TokenStream) -> TokenStream {
    if let Err(err) = check_no_tenancy_args(attr, "tenancy_admin") {
        return proc_macro::TokenStream::from(err.to_compile_error());
    }

    let smart_contract_method = match parse::<ImplItemFn>(item) {
        Ok(syntax_tree) => syntax_tree,
        Err(err) => return proc_macro::TokenStream::from(err.to_compile_error()),
    };

    impl_smart_contract_tenancy_macro(SecuredPurpose::Management, smart_contract_method)
}

/// Marks a method that initiates a cross-pod call; its result is delivered to
/// the matching `#[callback]` method.
#[proc_macro_attribute]
pub fn xpod(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let smart_contract_query_method = match parse::<ImplItemFn>(item) {
        Ok(syntax_tree) => syntax_tree,
        Err(err) => return proc_macro::TokenStream::from(err.to_compile_error()),
    };

    impl_smart_contract_xpod_macro(smart_contract_query_method)
}

/// Marks the callback for an `#[xpod]` method `name`. It must be called
/// `name_callback` and take `(xpod_id: String, result: Result<T, String>)`.
#[proc_macro_attribute]
pub fn callback(attr: TokenStream, item: TokenStream) -> TokenStream {
    let smart_contract_query_method = match parse::<ImplItemFn>(item) {
        Ok(syntax_tree) => syntax_tree,
        Err(err) => return proc_macro::TokenStream::from(err.to_compile_error()),
    };

    let meta = match parse::<Meta>(attr) {
        Ok(attr) => attr,
        Err(err) => return proc_macro::TokenStream::from(err.to_compile_error()),
    };

    let Meta::Path(path) = &meta else {
        return proc_macro::TokenStream::from(
            syn::Error::new_spanned(meta, "invalid attribute".to_string()).to_compile_error(),
        );
    };

    let Some(path) = path.get_ident() else {
        return proc_macro::TokenStream::from(
            syn::Error::new_spanned(
                meta,
                "invalid assosiated function name in callback macro".to_string(),
            )
            .to_compile_error(),
        );
    };

    impl_smart_contract_callback_macro(smart_contract_query_method, path.to_string())
}

/// Marks the associated function (no receiver) that builds the initial
/// applet state; it becomes the `init` export.
#[proc_macro_attribute]
pub fn constructor(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let smart_contract_constructor = match parse::<ImplItemFn>(item) {
        Ok(syntax_tree) => syntax_tree,
        Err(err) => return proc_macro::TokenStream::from(err.to_compile_error()),
    };

    impl_smart_contract_constructor_macro(smart_contract_constructor)
}

/// Declares an event type published through the given publisher applet
/// (a string literal address or an expression), and a local `emit!` macro.
#[proc_macro_attribute]
pub fn event(attr: TokenStream, item: TokenStream) -> TokenStream {
    let event_struct = match parse::<ItemStruct>(item) {
        Ok(syntax_tree) => syntax_tree,
        Err(err) => return proc_macro::TokenStream::from(err.to_compile_error()),
    };

    impl_event_macro(attr, event_struct)
}
