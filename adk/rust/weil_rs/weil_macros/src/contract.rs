use proc_macro2::{Ident, Literal, Span, TokenStream};
use quote::quote;
use syn::{
    parse,
    punctuated::Punctuated,
    token::{Comma, Dot, Paren},
    Block, Expr, ExprCall, ExprField, ExprMethodCall, ExprPath, FnArg, GenericArgument, ImplItem,
    ImplItemFn, ItemImpl, Member, Meta, Pat, Path, PathArguments, PathSegment, ReturnType,
    Signature, Token, Type, TypePath,
};

pub enum QueryOpaqueKind {
    Stream,
    Plottable,
    Ordinary,
}

impl QueryOpaqueKind {
    fn is_ordinary(&self) -> bool {
        matches!(self, QueryOpaqueKind::Ordinary)
    }
}

#[derive(Debug, Clone, Copy)]
enum SmartContractMethodAnnotationKind {
    Mutation,
    Query,
    QueryStream,
    QueryPlottable,
    Constructor(bool), // is_async
}

impl std::fmt::Display for SmartContractMethodAnnotationKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SmartContractMethodAnnotationKind::Mutation => "mutate",
            SmartContractMethodAnnotationKind::Query => "query",
            SmartContractMethodAnnotationKind::QueryStream => "query_stream",
            SmartContractMethodAnnotationKind::QueryPlottable => "query_plottable",
            SmartContractMethodAnnotationKind::Constructor(_) => "mutate",
        })
    }
}

fn snake_to_camel_case(snake_case: &str) -> String {
    let mut camel_case = String::new();
    let mut capitalize_next = true;

    for c in snake_case.chars() {
        if c == '_' {
            capitalize_next = true;
        } else {
            if capitalize_next {
                camel_case.push(c.to_ascii_uppercase());
                capitalize_next = false;
            } else {
                camel_case.push(c);
            }
        }
    }

    camel_case
}

fn is_eq(ty: &Type, other: &str) -> bool {
    let Type::Path(ty) = ty else { return false };

    let Some(path) = ty.path.get_ident() else {
        return false;
    };

    path == other
}

/// Finds a method parameter whose type satisfies `type_matches`, returning
/// its identifier. Used by `impl_smart_contract_secured_macro` to detect a
/// `SecuredOrg`-typed parameter — a *type*-based which the WIDL author
/// fully controls and this macro can't rely on that a method is multi-tenant
/// org should be resolved from this call's own arguments, no this deployment's
/// `--organization` metadata.
fn find_typed_param(
    inputs: &Punctuated<FnArg, Comma>,
    type_matches: impl Fn(&Type) -> bool,
) -> Option<Ident> {
    inputs.iter().find_map(|arg| {
        let FnArg::Typed(pat_ty) = arg else {
            return None;
        };
        let Pat::Ident(pat_ident) = &*pat_ty.pat else {
            return None;
        };
        if type_matches(&pat_ty.ty) {
            Some(pat_ident.ident.clone())
        } else {
            None
        }
    })
}

fn ok_err_ty_from_result(ty: &Type) -> Option<(&Type, &Type)> {
    let Type::Path(ty) = ty else {
        return None;
    };

    let ty = ty.path.segments.first()?;

    let ty_name = ty.ident.to_string();

    if ty_name != "Result" {
        return None;
    }

    let PathArguments::AngleBracketed(path) = &ty.arguments else {
        return None;
    };

    let mut args = path.args.iter();
    let (Some(GenericArgument::Type(ok_ty)), Some(GenericArgument::Type(err_ty)), None) =
        (args.next(), args.next(), args.next())
    else {
        return None;
    };

    Some((ok_ty, err_ty))
}

fn process_method_macro(meta: &Meta) -> Option<(String, Option<String>)> {
    let mut meta_arg: Option<String> = None;

    let path = match meta {
        Meta::Path(path) => path,
        Meta::List(list) => {
            match syn::parse2::<Ident>(list.tokens.clone()) {
                Ok(val) => meta_arg = Some(val.to_string()),
                Err(_) => return None,
            }

            &list.path
        }
        Meta::NameValue(_) => return None,
    };

    let mut segments = path.segments.iter();
    let (Some(macro_name_path_seg), None) = (segments.next(), segments.next()) else {
        return None;
    };

    if !macro_name_path_seg.arguments.is_none() {
        return None;
    }

    let macro_name = macro_name_path_seg.ident.to_string();

    Some((macro_name, meta_arg))
}

/// Exported methods take named arguments (decoded from a JSON object by
/// name), so destructuring patterns like `(a, b): (u32, u32)` are rejected.
#[allow(clippy::type_complexity)]
fn struct_fields_from_method_args(
    args: &Punctuated<FnArg, Comma>,
) -> syn::Result<(Vec<TokenStream>, Vec<&Ident>, Vec<&Type>)> {
    let mut struct_fields = vec![];
    let mut args_name_vec = vec![];
    let mut args_ty_vec = vec![];

    for arg in args {
        let FnArg::Typed(pat_ty) = arg else {
            continue;
        };
        let pat = &*pat_ty.pat;

        match pat {
            Pat::Ident(pat_ident) => {
                args_name_vec.push(&pat_ident.ident);
                args_ty_vec.push(pat_ty.ty.as_ref());
            }
            other => {
                return Err(syn::Error::new_spanned(
                    other,
                    "arguments of an exported applet method must be plain identifiers, e.g. `amount: u64`",
                ))
            }
        }
        struct_fields.push(quote! {
            #pat_ty,
        });
    }

    Ok((struct_fields, args_name_vec, args_ty_vec))
}

// for example: for method `fn add(name: String, number: u64)` gives `contract.add(args.name, args.number)`
fn method_call_expr(method_name: &Ident, method_args: Vec<&Ident>) -> Expr {
    let mut args_sequence: Punctuated<Expr, Comma> = Punctuated::new();

    for arg in method_args {
        args_sequence.push(Expr::Field(ExprField {
            attrs: vec![],
            base: Box::new(Expr::Path(ExprPath {
                attrs: vec![],
                qself: None,
                path: Path::from(Ident::new("args", Span::call_site())),
            })),
            dot_token: Dot::default(),
            member: Member::Named(arg.clone()),
        }))
    }

    Expr::MethodCall(ExprMethodCall {
        attrs: vec![],
        receiver: Box::new(Expr::Path(ExprPath {
            attrs: vec![],
            qself: None,
            path: Path::from(Ident::new("smart_contract", Span::call_site())),
        })),
        dot_token: Dot::default(),
        method: method_name.clone(),
        turbofish: None,
        paren_token: Paren::default(),
        args: args_sequence,
    })
}

fn classmethod_call_expr(
    struct_name: &TypePath,
    method_name: &Ident,
    method_args: Vec<&Ident>,
) -> Expr {
    let mut args_sequence: Punctuated<Expr, Comma> = Punctuated::new();

    for arg in method_args {
        args_sequence.push(Expr::Field(ExprField {
            attrs: vec![],
            base: Box::new(Expr::Path(ExprPath {
                attrs: vec![],
                qself: None,
                path: Path::from(Ident::new("args", Span::call_site())),
            })),
            dot_token: Dot::default(),
            member: Member::Named(arg.clone()),
        }))
    }

    let mut name_path_segment: Punctuated<PathSegment, Token![::]> =
        struct_name.path.segments.clone();
    name_path_segment.push(PathSegment {
        ident: method_name.clone(),
        arguments: PathArguments::None,
    });

    Expr::Call(ExprCall {
        attrs: vec![],
        func: Box::new(Expr::Path(ExprPath {
            attrs: vec![],
            qself: None,
            path: Path {
                leading_colon: None,
                segments: name_path_segment,
            },
        })),
        paren_token: Paren::default(),
        args: args_sequence,
    })
}

fn try_method_call_or_return_control_flow(
    method_name: &Ident,
    method_call_expr: &Expr,
    return_ty: &ReturnType,
    is_async: bool,
) -> (TokenStream, TokenStream) {
    let non_result_return_ty_method_call_expr = if is_async {
        quote! {
            let result = ::weil_rs::runtime::Runtime::spawn_task(#method_call_expr);
        }
    } else {
        quote! {
            let result = #method_call_expr;
        }
    };

    let ReturnType::Type(_, return_ty) = return_ty else {
        return (non_result_return_ty_method_call_expr, quote! {()});
    };

    let resp = (non_result_return_ty_method_call_expr, quote! {#return_ty});

    let Type::Path(ty) = return_ty.as_ref() else {
        return resp;
    };

    let path = &ty.path.segments;
    let Some(core_ty) = path.last() else {
        return resp;
    };

    let method_name_str_literal = Literal::string(&method_name.to_string());

    if core_ty.ident != "Result" {
        return resp;
    }

    let generic_args = &core_ty.arguments;

    let return_ty_token_stream: TokenStream = match generic_args {
        PathArguments::AngleBracketed(generic_args) => {
            let generic_args_segment = &generic_args.args;
            // if generic arguments inside `Result<...>` if more than two than probably it's some different type
            if generic_args_segment.len() > 2 {
                return resp;
            }

            let Some(GenericArgument::Type(ty)) = generic_args_segment.first() else {
                return resp;
            };

            quote! {#ty}
        }
        PathArguments::None | PathArguments::Parenthesized(_) => return resp,
    };

    if is_async {
        (
            quote! {
                let result = match ::weil_rs::runtime::Runtime::spawn_task(#method_call_expr) {
                    Ok(val) => val,
                    Err(err) => {
                        return Err(::weil_rs::errors::WeilError::new_function_returned_with_error(#method_name_str_literal.to_string(), err))
                    }
                };
            },
            return_ty_token_stream,
        )
    } else {
        (
            quote! {
                let result = match #method_call_expr {
                    Ok(val) => val,
                    Err(err) => {
                        return Err(::weil_rs::errors::WeilError::new_function_returned_with_error(#method_name_str_literal.to_string(), err))
                    }
                };
            },
            return_ty_token_stream,
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn wasm_inteface_template(
    struct_path: &TypePath,
    method_name: &Ident,
    return_ty: &ReturnType,
    args_struct_name: &Ident,
    method_args: Vec<&Ident>,
    method_arg_types: Vec<&Type>,
    method_annotation_kind: SmartContractMethodAnnotationKind,
    macro_name: String,
    is_async: bool,
) -> Option<TokenStream> {
    let method_name_str = method_name.to_string();
    let method_name_str_literal = Literal::string(&method_name_str);
    let is_args = !method_args.is_empty();

    let args_snippet = if is_args {
        quote! {
            let args = match args {
                Ok(args) => args,
                Err(err) => return Err(::weil_rs::errors::WeilError::new_method_argument_deserialization_error(#method_name_str_literal.to_string(), err))
            };
        }
    } else {
        quote! {}
    };

    let state_and_args_snippet = if is_args {
        if macro_name == "callback" {
            // A callback with the wrong parameters gets no export here; the
            // `#[callback]` attribute reports the error.
            let method_arg_ty = *method_arg_types.get(1)?;

            let (ok_ty, _) = ok_err_ty_from_result(method_arg_ty)?;

            quote! {
                let (mut smart_contract, mut args) = ::weil_rs::runtime::Runtime::state_and_args::<#struct_path, CallbackArgs>();

                let args = match args {
                    Ok(args) => args,
                    Err(err) => return Err(::weil_rs::errors::WeilError::new_method_argument_deserialization_error(#method_name_str_literal.to_string(), err))
                };

                let xpod_id = args.xpod_id;
                let args = ::weil_rs::utils::try_into_result::<#ok_ty>(args.result);

                struct Args {
                    result: #method_arg_ty,
                    xpod_id: String
                }

                let args = Args {
                    result: args,
                    xpod_id,
                };
            }
        } else {
            quote! {
                let (mut smart_contract, mut args) = ::weil_rs::runtime::Runtime::state_and_args::<#struct_path, #args_struct_name>();
                #args_snippet
            }
        }
    } else {
        quote! {
            let mut smart_contract = ::weil_rs::runtime::Runtime::state::<#struct_path>();
        }
    };

    match method_annotation_kind {
        SmartContractMethodAnnotationKind::Mutation => {
            let core_method_name =
                Ident::new(&format!("{}_core", method_name_str), Span::call_site());
            let method_call_expr = method_call_expr(method_name, method_args);
            let (method_call_control_flow, return_ty) = try_method_call_or_return_control_flow(
                method_name,
                &method_call_expr,
                return_ty,
                is_async,
            );

            Some(quote! {
                fn #core_method_name() -> Result<::weil_rs::runtime::WeilValue<#struct_path, #return_ty>, ::weil_rs::errors::WeilError> {
                    #state_and_args_snippet

                    #method_call_control_flow

                    Ok(::weil_rs::runtime::WeilValue::new_with_state_and_ok_value(smart_contract, result))
                }

                #[doc(hidden)]
                #[no_mangle]
                pub extern "C" fn #method_name() {
                    let result = #core_method_name();
                    ::weil_rs::runtime::Runtime::set_state_and_result(result);
                }
            })
        }
        SmartContractMethodAnnotationKind::Query
        | SmartContractMethodAnnotationKind::QueryStream
        | SmartContractMethodAnnotationKind::QueryPlottable => {
            let core_method_name =
                Ident::new(&format!("{}_core", method_name_str), Span::call_site());
            let method_call_expr = method_call_expr(method_name, method_args);
            let (method_call_control_flow, return_ty) = try_method_call_or_return_control_flow(
                method_name,
                &method_call_expr,
                return_ty,
                is_async,
            );

            Some(quote! {
                fn #core_method_name() -> Result<#return_ty, ::weil_rs::errors::WeilError> {
                    #state_and_args_snippet

                    #method_call_control_flow

                    Ok(result)
                }

                #[doc(hidden)]
                #[no_mangle]
                pub extern "C" fn #method_name() {
                    let result = #core_method_name();
                    ::weil_rs::runtime::Runtime::set_result(result);
                }
            })
        }
        SmartContractMethodAnnotationKind::Constructor(is_async) => {
            let init_call_expr = classmethod_call_expr(struct_path, method_name, method_args);
            let (method_call_control_flow, _) = try_method_call_or_return_control_flow(
                method_name,
                &init_call_expr,
                return_ty,
                is_async,
            );

            let args_snippet = if is_args {
                quote! {
                    let args = ::weil_rs::runtime::Runtime::args::<#args_struct_name>();
                    #args_snippet
                }
            } else {
                quote! {}
            };

            Some(quote! {
                fn core_init() -> Result<::weil_rs::runtime::WeilValue<#struct_path, ()>, ::weil_rs::errors::WeilError> {
                    #args_snippet

                    #method_call_control_flow

                    Ok(::weil_rs::runtime::WeilValue::new_with_state_and_ok_value(result, ()))
                }

                #[doc(hidden)]
                #[no_mangle]
                pub extern "C" fn init() {
                    let result = core_init();
                    ::weil_rs::runtime::Runtime::set_state_and_result(result);
                }
            })
        }
    }
}

pub fn impl_smart_contract_macro(impl_smart_contract: ItemImpl) -> proc_macro::TokenStream {
    let mut method_args_struct_vec = vec![];
    let mut wasm_interface_funcs = vec![];
    let mut method_kind_mapping = vec![];
    let self_ty = &*impl_smart_contract.self_ty;

    let Type::Path(struct_path) = self_ty else {
        return proc_macro::TokenStream::from(
            syn::Error::new_spanned(
                self_ty,
                "`smart_contract` macro can only be applied to `impl` associated with the WeilApplet state struct",
            )
            .to_compile_error(),
        );
    };

    let mut has_constructor: Option<&ImplItemFn> = None;

    for item in &impl_smart_contract.items {
        let ImplItem::Fn(method) = item else {
            continue;
        };

        let method_name = &method.sig.ident;
        let attrs = &method.attrs;
        let is_async = method.sig.asyncness.is_some();

        if attrs.is_empty() {
            continue;
        }

        let mut index = 0;

        while let Some(ident) = attrs[index].meta.path().get_ident() {
            if ident == "doc" {
                index += 1;
            } else {
                break;
            }
        }

        let attr = &attrs[index];
        let meta = &attr.meta;

        let Some((macro_name, macro_arg)) = process_method_macro(meta) else {
            continue;
        };

        let method_annotation_kind =
            if macro_name == "mutate" || macro_name == "xpod" || macro_name == "callback" {
                SmartContractMethodAnnotationKind::Mutation
            } else if macro_name == "query" {
                if let Some(macro_arg) = macro_arg {
                    if macro_arg == "stream" {
                        SmartContractMethodAnnotationKind::QueryStream
                    } else if macro_arg == "plottable" {
                        SmartContractMethodAnnotationKind::QueryPlottable
                    } else {
                        SmartContractMethodAnnotationKind::Query
                    }
                } else {
                    SmartContractMethodAnnotationKind::Query
                }
            } else if macro_name == "constructor" {
                if let Some(previous_span) = has_constructor {
                    return proc_macro::TokenStream::from(
                        syn::Error::new_spanned(
                            &previous_span.sig.ident,
                            "duplicate constructor definition found, first one is declared here",
                        )
                        .to_compile_error(),
                    );
                } else {
                    has_constructor = Some(method);
                }

                SmartContractMethodAnnotationKind::Constructor(is_async)
            } else {
                continue;
            };

        let kind_literal = Literal::string(&method_annotation_kind.to_string());
        let method_name_literal = Literal::string(&method_name.to_string());

        method_kind_mapping.push(quote! {
            method_kind_mapping.insert(#method_name_literal, #kind_literal);
        });

        let args_struct_name = Ident::new(
            &format!("{}Args", snake_to_camel_case(&method_name.to_string())),
            Span::call_site(),
        );

        let (struct_fields, args_name_vec, args_ty_vec) =
            match struct_fields_from_method_args(&method.sig.inputs) {
                Ok(fields) => fields,
                Err(err) => return err.to_compile_error().into(),
            };

        method_args_struct_vec.push(quote! {
            #[derive(Debug, ::weil_rs::__private::serde::Deserialize)]
            #[serde(crate = "::weil_rs::__private::serde")]
            struct #args_struct_name {
                #(#struct_fields)*
            }
        });

        if let Some(tokens) = wasm_inteface_template(
            struct_path,
            method_name,
            &method.sig.output,
            &args_struct_name,
            args_name_vec,
            args_ty_vec,
            method_annotation_kind,
            macro_name,
            is_async,
        ) {
            wasm_interface_funcs.push(tokens);
        }
    }

    let new_func = quote! {
        #[derive(Debug, ::weil_rs::__private::serde::Deserialize)]
        #[serde(crate = "::weil_rs::__private::serde")]
        struct CallbackArgs {
            result: Result<String, ::weil_rs::errors::WeilError>,
            xpod_id: String,
        }

        #[doc(hidden)]
                #[no_mangle]
        pub extern "C" fn __new(len: usize, _id: u8) -> i32 {
            let ptr = ::weil_rs::runtime::Runtime::allocate(len);

            ptr as _
        }

        #[doc(hidden)]
                #[no_mangle]
        pub extern "C" fn __free(ptr: usize, len: usize) {
            // SAFETY: only the host calls `__free`, and only with a pointer it
            // obtained from `__new(len)` for this same `len`, exactly once.
            unsafe { ::weil_rs::runtime::Runtime::deallocate(ptr, len) };
        }
    };

    let method_kind_data_func = quote! {
        #[doc(hidden)]
                #[no_mangle]
        pub extern "C" fn method_kind_data() {
            let mut method_kind_mapping: std::collections::BTreeMap<&'static str, &'static str> = std::collections::BTreeMap::default();

            #(#method_kind_mapping)*

            ::weil_rs::runtime::Runtime::set_result(Ok(method_kind_mapping));
        }
    };

    let init_func = if has_constructor.is_none() {
        quote! {
            #[doc(hidden)]
                #[no_mangle]
            pub extern "C" fn init() {
                let smart_contract_state = #struct_path::default();
                let result = Ok(::weil_rs::runtime::WeilValue::new_with_state_and_ok_value(smart_contract_state, ()));
                ::weil_rs::runtime::Runtime::set_state_and_result(result);
            }
        }
    } else {
        quote! {}
    };

    quote! {
        #impl_smart_contract
        #(#method_args_struct_vec)*
        #new_func
        #method_kind_data_func
        #init_func
        #(#wasm_interface_funcs)*
    }
    .into()
}

fn check_macro_applied_method_signature(
    sig: &Signature,
    kind: &'static str,
) -> Result<(), proc_macro::TokenStream> {
    // TODO - implement all the constraints which signature should follow for example method should not be `async`,
    // or generic parameters.
    let Some(first_arg) = sig.inputs.first() else {
        return Err(proc_macro::TokenStream::from(
            syn::Error::new_spanned(
                sig,
                format!("`{}` macro can only be applied to a method", kind),
            )
            .to_compile_error(),
        ));
    };

    let FnArg::Receiver(_) = first_arg else {
        return Err(proc_macro::TokenStream::from(
            syn::Error::new_spanned(
                sig,
                format!("`{}` macro can only be applied to a method", kind),
            )
            .to_compile_error(),
        ));
    };

    Ok(())
}

fn impl_smart_contract_method_macro(item: ImplItemFn) -> proc_macro::TokenStream {
    let sig = &item.sig;

    if let Err(err) = check_macro_applied_method_signature(sig, "mutate") {
        return err;
    };

    quote! {
        #item
    }
    .into()
}

pub fn impl_smart_contract_mutate_macro(
    smart_contract_mutate_method: ImplItemFn,
) -> proc_macro::TokenStream {
    impl_smart_contract_method_macro(smart_contract_mutate_method)
}

pub fn impl_smart_contract_query_macro(
    smart_contract_query_method: ImplItemFn,
    query_opaque_kind: QueryOpaqueKind,
) -> proc_macro::TokenStream {
    if !query_opaque_kind.is_ordinary()
        && !validate_query_opaque_return_type(&smart_contract_query_method.sig.output)
    {
        return proc_macro::TokenStream::from(
            syn::Error::new_spanned(
                smart_contract_query_method.sig.output.clone(),
                "#query(stream) or #query(plottable) macro can only have return types that contain ByteStream or Plottable",
            )
            .to_compile_error(),
        );
    }

    impl_smart_contract_method_macro(smart_contract_query_method)
}

/// Which `KeyPurpose` `#[secured_user]`/`#[secured_admin]` requires.
/// `Management` is treated as a superset of `Execution` (an org admin can
/// do anything a regular member can), so there are only two distinct
/// outcomes, not three: requiring `Execution` accepts either purpose;
/// requiring `Management` accepts only `Management` and rejects an
/// `Execution`-only caller.
pub enum SecuredPurpose {
    /// `#[secured_user]` — accepts `Execution` or `Management`.
    Execution,
    /// `#[secured_admin]` — accepts `Management` only.
    Management,
}

/// A boolean expression over literal `"group.subgroup"` candidates — the
/// parsed form of `#[secured_user]`/`#[secured_admin]`'s attribute tokens.
/// Precedence matches Rust's own `!`/`&&`/`||`: `!` binds tightest, then
/// `&`, then `|`, so `!x1 | x2 & x3` parses as `(!x1) | (x2 & x3)`; `&`/`|`
/// are left-associative and parentheses override. See
/// [`impl_smart_contract_secured_macro`] for what each shape means.
pub enum SecuredExpr {
    Atom(String),
    Not(Box<SecuredExpr>),
    And(Box<SecuredExpr>, Box<SecuredExpr>),
    Or(Box<SecuredExpr>, Box<SecuredExpr>),
}

impl syn::parse::Parse for SecuredExpr {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        parse_secured_or(input)
    }
}

fn parse_secured_or(input: syn::parse::ParseStream) -> syn::Result<SecuredExpr> {
    let mut lhs = parse_secured_and(input)?;
    while input.peek(Token![|]) {
        input.parse::<Token![|]>()?;
        let rhs = parse_secured_and(input)?;
        lhs = SecuredExpr::Or(Box::new(lhs), Box::new(rhs));
    }
    Ok(lhs)
}

fn parse_secured_and(input: syn::parse::ParseStream) -> syn::Result<SecuredExpr> {
    let mut lhs = parse_secured_atom(input)?;
    while input.peek(Token![&]) {
        input.parse::<Token![&]>()?;
        let rhs = parse_secured_atom(input)?;
        lhs = SecuredExpr::And(Box::new(lhs), Box::new(rhs));
    }
    Ok(lhs)
}

fn parse_secured_atom(input: syn::parse::ParseStream) -> syn::Result<SecuredExpr> {
    if input.peek(Token![!]) {
        input.parse::<Token![!]>()?;
        Ok(SecuredExpr::Not(Box::new(parse_secured_atom(input)?)))
    } else if input.peek(syn::token::Paren) {
        let content;
        syn::parenthesized!(content in input);
        let inner = parse_secured_or(&content)?;
        if !content.is_empty() {
            return Err(content.error("unexpected token after expression"));
        }
        Ok(inner)
    } else {
        Ok(SecuredExpr::Atom(input.parse::<syn::LitStr>()?.value()))
    }
}

fn split_secured_literal(literal: &str) -> (String, String) {
    let items: Vec<&str> = literal.split('.').collect();
    let group = items.last().copied().unwrap_or_default().to_string();
    let sub_group = if items.len() > 1 {
        items[..items.len() - 1].join("_")
    } else {
        String::new()
    };

    (group, sub_group)
}

fn collect_secured_groups(expr: &SecuredExpr, groups: &mut std::collections::BTreeSet<String>) {
    match expr {
        SecuredExpr::Atom(literal) => {
            groups.insert(split_secured_literal(literal).0);
        }
        SecuredExpr::Not(inner) => collect_secured_groups(inner, groups),
        SecuredExpr::And(lhs, rhs) | SecuredExpr::Or(lhs, rhs) => {
            collect_secured_groups(lhs, groups);
            collect_secured_groups(rhs, groups);
        }
    }
}

/// Splits one `"group.subgroup"` literal into `(group, sub_group)`, and
/// emits a call to the shared `__secured_check` closure `build_secured_method`
/// defines — last segment is `group`, the rest joined by `_` is `sub_group`;
/// no `.` means org-level. Each call yields a three-valued
/// `weil_rs::secured::SecuredOutcome`, and `Not`/`And`/`Or` nodes combine
/// them with `secured_not`/`secured_and`/`secured_or`. The right operand of
/// `And`/`Or` is passed as a closure, so a candidate on the losing side of an
/// already-decided `&`/`|` is never even queried.
fn gen_secured_expr(expr: &SecuredExpr) -> TokenStream {
    match expr {
        SecuredExpr::Atom(literal) => {
            let (group, sub_group) = split_secured_literal(literal);
            quote! { __secured_check(#group, #sub_group) }
        }
        SecuredExpr::Not(inner) => {
            let inner = gen_secured_expr(inner);
            quote! { ::weil_rs::secured::secured_not(#inner) }
        }
        SecuredExpr::And(lhs, rhs) => {
            let lhs = gen_secured_expr(lhs);
            let rhs = gen_secured_expr(rhs);
            quote! { ::weil_rs::secured::secured_and(#lhs, || #rhs) }
        }
        SecuredExpr::Or(lhs, rhs) => {
            let lhs = gen_secured_expr(lhs);
            let rhs = gen_secured_expr(rhs);
            quote! { ::weil_rs::secured::secured_or(#lhs, || #rhs) }
        }
    }
}

/// Shared by both [`impl_smart_contract_secured_macro`] (metadata mode) and
/// [`impl_smart_contract_tenancy_macro`] (parameter mode). Defines one
/// `__secured_check(group, sub_group) -> SecuredOutcome` closure — resolves
/// `identity::<group>`, checks `key_has_purpose` against the qualified key,
/// folding in the bare-key fallback for a subgrouped candidate — then
/// evaluates `ok_expr` (built from calls to it, combined with
/// `weil_rs::secured::{secured_and, secured_or, secured_not}`) and grants
/// access only when it comes out `Some(true)`.
///
/// The caller's org-level key is checked first, once per org in
/// `root_groups`. When that check passes, access is granted right away and
/// `ok_expr` is not evaluated. Parameter mode passes no `root_groups`, so
/// this never applies to it.
///
/// A candidate that cannot be checked (bad org name, no key manager, a
/// failed cross-contract call) is *unknown* (`None`), not `false`. That
/// still never blocks access through an `|`-alternative that is fine, and
/// it keeps `!` fail-closed: negating an unknown stays unknown, so a broken
/// lookup can never be what grants access.
///
/// `prelude` runs before the closure is defined, for whatever local
/// variables `ok_expr` needs beyond the closure itself (parameter mode uses
/// it to resolve the caller's one runtime candidate; metadata mode doesn't
/// need it).
fn build_secured_method(
    purpose: SecuredPurpose,
    prelude: TokenStream,
    root_groups: Vec<String>,
    ok_expr: TokenStream,
    smart_contract_method: ImplItemFn,
) -> proc_macro::TokenStream {
    let mut curr_block = smart_contract_method.block.clone();

    let purpose_check: TokenStream = match purpose {
        SecuredPurpose::Execution => quote! {
            if !__secured_ok {
                return Err("sender address not authorized".to_string());
            }
        },
        SecuredPurpose::Management => quote! {
            if !__secured_ok {
                return Err("sender address not authorized: Management required".to_string());
            }
        },
    };

    // What one candidate's own Execution/Management results mean for this
    // method's required purpose — Management counts as a superset of
    // Execution (see `SecuredPurpose`'s own doc comment). Management is only
    // queried when Execution alone has not already granted it.
    let purpose_result_expr: TokenStream = match purpose {
        SecuredPurpose::Execution => quote! {
            ::weil_rs::secured::secured_or(
                holds(::weil_contracts::key_management::KeyPurpose::Execution),
                || holds(::weil_contracts::key_management::KeyPurpose::Management),
            )
        },
        SecuredPurpose::Management => quote! {
            holds(::weil_contracts::key_management::KeyPurpose::Management)
        },
    };

    let root_groups = root_groups.iter().map(|group| quote! { #group });

    let stream = quote! {
        {
            #prelude

            let __secured_origin_addr = ::weil_rs::runtime::Runtime::origin();

            let __secured_check_key = |group: &str, key: String| -> ::weil_rs::secured::SecuredOutcome {
                let identity_contract_name = format!("identity::{}", group);
                let identity_addr = match ::weil_rs::runtime::Runtime::contract_id_for_name(&identity_contract_name) {
                    Ok(addr) => addr,
                    Err(err) => {
                        ::weil_rs::runtime::Runtime::debug_log(&format!(
                            "secured: candidate group '{}' did not resolve, treating as unknown: {}",
                            group, err
                        ));
                        return None;
                    }
                };

                #[derive(::weil_rs::__private::serde::Serialize)]
                #[serde(crate = "::weil_rs::__private::serde")]
                struct IdentityArgs {
                    key: String,
                }

                let identity_args = ::weil_rs::__private::serde_json::to_string(&IdentityArgs {
                    key: "key_management_addr".to_string(),
                })
                .expect("identity lookup arguments always serialize");

                let key_manager_addr = match ::weil_rs::runtime::Runtime::call_contract::<Option<String>>(
                    identity_addr,
                    "get_data".to_string(),
                    Some(identity_args),
                ) {
                    Ok(Some(addr)) => addr,
                    Ok(None) => {
                        ::weil_rs::runtime::Runtime::debug_log(&format!(
                            "secured: candidate group '{}' has no key manager, treating as unknown",
                            group
                        ));
                        return None;
                    }
                    Err(err) => {
                        ::weil_rs::runtime::Runtime::debug_log(&format!(
                            "secured: candidate group '{}' key manager lookup failed, treating as unknown: {}",
                            group, err
                        ));
                        return None;
                    }
                };

                #[derive(::weil_rs::__private::serde::Serialize)]
                #[serde(crate = "::weil_rs::__private::serde")]
                struct KeyPurposeArgs {
                    key: String,
                    purpose: ::weil_contracts::key_management::KeyPurpose,
                }

                // `None` when the call itself failed.
                let check_purpose = |purpose: ::weil_contracts::key_management::KeyPurpose| -> ::weil_rs::secured::SecuredOutcome {
                    let args = KeyPurposeArgs { key: key.clone(), purpose };

                    match ::weil_rs::runtime::Runtime::call_contract::<bool>(
                        key_manager_addr.clone(),
                        "key_has_purpose".to_string(),
                        Some(
                            ::weil_rs::__private::serde_json::to_string(&args)
                                .expect("purpose check arguments always serialize"),
                        ),
                    ) {
                        Ok(result) => Some(result),
                        Err(err) => {
                            ::weil_rs::runtime::Runtime::debug_log(&format!(
                                "secured: candidate group '{}' purpose check failed, treating as unknown: {}",
                                group, err
                            ));
                            None
                        }
                    }
                };

                let holds = |purpose: ::weil_contracts::key_management::KeyPurpose| -> ::weil_rs::secured::SecuredOutcome {
                    check_purpose(purpose)
                };

                #purpose_result_expr
            };

            let __secured_root_groups: &[&str] = &[#(#root_groups),*];
            let __secured_root_outcomes: Vec<(&str, ::weil_rs::secured::SecuredOutcome)> =
                __secured_root_groups
                    .iter()
                    .map(|group| {
                        (
                            *group,
                            __secured_check_key(group, __secured_origin_addr.clone()),
                        )
                    })
                    .collect();

            let __secured_root_outcome = |group: &str| -> Option<::weil_rs::secured::SecuredOutcome> {
                __secured_root_outcomes
                    .iter()
                    .find(|(root_group, _)| *root_group == group)
                    .map(|(_, outcome)| *outcome)
            };

            let __secured_check = |group: &str, sub_group: &str| -> ::weil_rs::secured::SecuredOutcome {
                let root_outcome = __secured_root_outcome(group)
                    .unwrap_or_else(|| __secured_check_key(group, __secured_origin_addr.clone()));

                if sub_group.is_empty() {
                    return root_outcome;
                }

                ::weil_rs::secured::secured_or(root_outcome, || {
                    __secured_check_key(
                        group,
                        format!("{}_{}", sub_group, __secured_origin_addr),
                    )
                })
            };

            // A caller whose org-level check passed is allowed without
            // evaluating the expression (`||` never runs `#ok_expr` then).
            let __secured_org_level_pass: bool = !__secured_root_outcomes.is_empty()
                && __secured_root_outcomes
                    .iter()
                    .all(|(_, outcome)| *outcome == Some(true));

            let __secured_ok: bool = __secured_org_level_pass || #ok_expr == Some(true);

            #purpose_check
        }
    };

    let mut new_block = match parse::<Block>(stream.into()) {
        Ok(block) => block,
        Err(err) => return err.to_compile_error().into(),
    };
    new_block.stmts.append(&mut curr_block.stmts);

    let mut new_func = smart_contract_method.clone();
    new_func.block = new_block;

    quote! {
        #new_func
    }
    .into()
}

/// Metadata mode: `expr` is a compile-time boolean expression over literal
/// `"group.subgroup"` candidates (`&`/`|`/parens — see [`SecuredExpr`]),
/// each split the same way as before (last segment is `group`, the rest
/// joined by `_` is `sub_group`; no `.` means org-level). See
/// [`build_secured_method`] for how it's evaluated, and
/// [`impl_smart_contract_tenancy_macro`] for the multi-tenant
/// parameter-mode equivalent — the two never apply to the same method.
pub fn impl_smart_contract_secured_macro(
    purpose: SecuredPurpose,
    expr: SecuredExpr,
    smart_contract_method: ImplItemFn,
) -> proc_macro::TokenStream {
    let mut root_groups = std::collections::BTreeSet::new();
    collect_secured_groups(&expr, &mut root_groups);
    let root_groups: Vec<String> = root_groups.into_iter().collect();
    let ok_expr = gen_secured_expr(&expr);
    build_secured_method(
        purpose,
        quote! {},
        root_groups,
        ok_expr,
        smart_contract_method,
    )
}

/// Parameter mode: `group` resolved from this call's own `SecuredOrg`
/// parameter, cross-checked against the caller's own `Runtime::org()` claim
/// before being trusted — the org never relaxes: a caller can only ever act
/// as the org they actually signed for.
///
/// `sub_group` is hierarchical, not just cross-checked. A caller whose claim
/// names a subgroup is narrowly scoped to exactly that subgroup — the
/// `SecuredSubgroup` parameter must match it exactly, checked against that
/// subgroup's own qualified key. A caller whose claim is org-level (no
/// subgroup) is checked against the bare org-level key instead, regardless
/// of what the `SecuredSubgroup` parameter says — holding a bare org-level
/// key is authority over the whole org, subgroups included. The parameter's
/// value still reaches the method body unchanged for its own business logic
/// (e.g. which ledger row to touch); it's only excluded from what gets
/// authorized in the org-level case.
///
/// An explicit empty-string subgroup on the claim (`Some("")`, as opposed to
/// the field being absent) is normalized to org-level before any of the
/// above — some wallet-org link data stores `""` rather than omitting the
/// field, and the two must mean the same thing here.
pub fn impl_smart_contract_tenancy_macro(
    purpose: SecuredPurpose,
    smart_contract_method: ImplItemFn,
) -> proc_macro::TokenStream {
    let Some(org_ident) = find_typed_param(&smart_contract_method.sig.inputs, |ty| {
        is_eq(ty, "SecuredOrg")
    }) else {
        return proc_macro::TokenStream::from(
            syn::Error::new_spanned(
                &smart_contract_method.sig,
                "#[tenancy_user]/#[tenancy_admin] requires a `SecuredOrg`-typed parameter on this method",
            )
            .to_compile_error(),
        );
    };
    let subgroup_ident = find_typed_param(&smart_contract_method.sig.inputs, |ty| {
        is_eq(ty, "SecuredSubgroup")
    });

    let resolve: TokenStream = if let Some(sg_ident) = &subgroup_ident {
        quote! {
            match __secured_claim_subgroup {
                Some(__secured_sg)
                    if __secured_ctx.org == #org_ident && Some(__secured_sg.clone()) == #sg_ident =>
                {
                    (#org_ident.clone(), __secured_sg)
                }
                // Org-level claim: broader authority spans every subgroup
                // beneath it, so it's checked against the bare org-level key
                // regardless of what subgroup (if any) was passed — the
                // parameter still reaches the method body for its own
                // business logic, it just isn't part of what's authorized.
                None if __secured_ctx.org == #org_ident => {
                    (#org_ident.clone(), String::new())
                }
                _ => return Err(
                    "secured: organization/subgroup argument does not match the caller's own org claim"
                        .to_string(),
                ),
            }
        }
    } else {
        quote! {
            match __secured_claim_subgroup {
                None if __secured_ctx.org == #org_ident => (#org_ident.clone(), String::new()),
                _ => return Err(
                    "secured: organization argument does not match the caller's own org claim, \
                     or the caller claimed a subgroup this method has no `SecuredSubgroup` \
                     parameter to confirm"
                        .to_string(),
                ),
            }
        }
    };

    let prelude = quote! {
        // Always exactly one candidate — the caller's own signed claim.
        let (__secured_group, __secured_sub_group): (String, String) = {
            let __secured_ctx = match ::weil_rs::runtime::Runtime::org() {
                Some(ctx) => ctx,
                None => return Err(
                    "secured: no organization context on this transaction — the signing wallet \
                     has no active org (run `wallet link-org`, then `wallet select-org --org <org>`)"
                        .to_string(),
                ),
            };
            // "" and no subgroup both mean org-level — some wallet-org link
            // data stores an explicit empty string rather than omitting the
            // field, and the two must be treated identically here.
            let __secured_claim_subgroup = __secured_ctx.subgroup.clone().filter(|s| !s.is_empty());
            #resolve
        };
    };
    let ok_expr = quote! { __secured_check(&__secured_group, &__secured_sub_group) };

    build_secured_method(purpose, prelude, vec![], ok_expr, smart_contract_method)
}

fn type_is_bytestream(ty: &Type) -> bool {
    let Type::Path(ty_path) = ty else {
        return false;
    };

    ty_path
        .path
        .segments
        .last()
        .is_some_and(|segment| segment.ident == "ByteStream")
}

fn type_is_plottable(ty: &Type) -> bool {
    let Type::Path(ty_path) = ty else {
        return false;
    };

    ty_path
        .path
        .segments
        .last()
        .is_some_and(|segment| segment.ident == "Plottable")
}

fn validate_query_opaque_return_type(return_type: &ReturnType) -> bool {
    let ReturnType::Type(_, ty) = return_type else {
        return false;
    };

    let Type::Path(ty_path) = &ty.as_ref() else {
        return false;
    };

    let segments = &ty_path.path.segments;
    let (Some(first_token), Some(last_token)) = (segments.first(), segments.last()) else {
        return false;
    };
    let last_token = &last_token.ident;

    // when solely ByteStream is returned
    if !first_token.ident.eq("Result") {
        return last_token.eq("ByteStream") || last_token.eq("Plottable");
    }

    if segments.len() != 1 {
        return false;
    };

    let PathArguments::AngleBracketed(generic_args) = &first_token.arguments else {
        return false;
    };

    // `Result<ByteStream, _>`: the first generic argument is the payload type.
    if let Some(GenericArgument::Type(ty)) = generic_args.args.first() {
        type_is_bytestream(ty) || type_is_plottable(ty)
    } else {
        false
    }
}

pub fn impl_smart_contract_xpod_macro(
    smart_contract_query_method: ImplItemFn,
) -> proc_macro::TokenStream {
    let sig = &smart_contract_query_method.sig;

    if let Err(err) = check_macro_applied_method_signature(sig, "mutate") {
        return err;
    };

    quote! {
        #smart_contract_query_method
    }
    .into()
}

pub fn impl_smart_contract_callback_macro(
    smart_contract_query_method: ImplItemFn,
    assosiated_method_name: String,
) -> proc_macro::TokenStream {
    let sig = &smart_contract_query_method.sig;

    if let Err(err) = check_macro_applied_method_signature(sig, "mutate") {
        return err;
    };

    let name = sig.ident.to_string();

    if name != format!("{}_callback", assosiated_method_name) {
        return proc_macro::TokenStream::from(
            syn::Error::new_spanned(
                &sig.output,
                format!("callback function name should be of the form `{{assosiated_func_name}}_callback`, instead got `{}`", name),
            )
            .to_compile_error(),
        );
    }

    let err_tokens: proc_macro::TokenStream = proc_macro::TokenStream::from(
        syn::Error::new_spanned(
            &sig.inputs,
            "callback function should only have two parameter, `xpod_id` with type `String` and `result` with type of the form `Result<T, String>`",
        )
        .to_compile_error(),
    );

    // `&mut self`, `xpod_id`, `result` and nothing else.
    let mut params_iter = sig.inputs.iter();
    let (Some(_receiver), Some(xpod_id_param), Some(result_param), None) = (
        params_iter.next(),
        params_iter.next(),
        params_iter.next(),
        params_iter.next(),
    ) else {
        return err_tokens;
    };

    let FnArg::Typed(xpod_id_ty) = xpod_id_param else {
        return err_tokens;
    };

    let FnArg::Typed(result_ty) = result_param else {
        return err_tokens;
    };

    let xpod_id_ty = &xpod_id_ty.ty;
    let result_ty = &result_ty.ty;

    if !is_eq(xpod_id_ty, "String") {
        return err_tokens;
    }

    if let Some((_, err_ty)) = ok_err_ty_from_result(result_ty) {
        if !is_eq(err_ty, "String") {
            return err_tokens;
        }
    } else {
        return err_tokens;
    }

    quote! {
        #smart_contract_query_method
    }
    .into()
}

pub fn impl_smart_contract_constructor_macro(
    smart_contract_constructor: ImplItemFn,
) -> proc_macro::TokenStream {
    let sig = &smart_contract_constructor.sig;

    if let Some(FnArg::Receiver(receiver)) = sig.inputs.first() {
        return proc_macro::TokenStream::from(
            syn::Error::new_spanned(
                receiver,
                "`constructor` macro can only be applied to a classmethod with no receiver",
            )
            .to_compile_error(),
        );
    }

    // TODO - check if ty is `Self` or Result<Self, ...>
    let ReturnType::Type(_, _ty) = &sig.output else {
        return proc_macro::TokenStream::from(
            syn::Error::new_spanned(
                &sig.output,
                "`constructor` macro can only be applied to a classmethod which returns `Self`",
            )
            .to_compile_error(),
        );
    };

    quote! {
        #smart_contract_constructor
    }
    .into()
}

#[cfg(test)]
mod signature_tests {
    use super::*;

    fn inputs(sig: &str) -> Punctuated<FnArg, Comma> {
        syn::parse_str::<Signature>(sig).unwrap().inputs
    }

    #[test]
    fn named_arguments_become_struct_fields() {
        let inputs = inputs("fn f(&mut self, amount: u64, to: String)");
        let (fields, names, _) = struct_fields_from_method_args(&inputs).unwrap();
        assert_eq!(fields.len(), 2);
        assert_eq!(
            names.iter().map(|n| n.to_string()).collect::<Vec<_>>(),
            ["amount", "to"]
        );
    }

    #[test]
    fn destructuring_arguments_are_a_compile_error_not_a_panic() {
        let inputs = inputs("fn f(&self, (a, b): (u32, u32))");
        let Err(err) = struct_fields_from_method_args(&inputs) else {
            panic!("destructuring argument was accepted");
        };
        assert!(err.to_string().contains("plain identifiers"));
    }

    #[test]
    fn result_types_split_into_ok_and_err() {
        let ty: Type = syn::parse_str("Result<u64, String>").unwrap();
        assert!(ok_err_ty_from_result(&ty).is_some());
        for not_split in ["Result<u64>", "Result<>", "Option<u64>", "u64"] {
            let ty: Type = syn::parse_str(not_split).unwrap();
            assert!(ok_err_ty_from_result(&ty).is_none(), "{not_split}");
        }
    }

    #[test]
    fn opaque_query_return_types() {
        for (src, ok) in [
            ("fn f(&self) -> ByteStream", true),
            ("fn f(&self) -> Result<Plottable, String>", true),
            ("fn f(&self) -> Result<u64, String>", false),
            ("fn f(&self) -> Result<>", false),
            ("fn f(&self)", false),
        ] {
            let sig = syn::parse_str::<Signature>(src).unwrap();
            assert_eq!(validate_query_opaque_return_type(&sig.output), ok, "{src}");
        }
    }
}

#[cfg(test)]
mod secured_expr_tests {
    use super::SecuredExpr;

    /// Renders the parse tree fully parenthesized, so each test pins down
    /// exactly how precedence and associativity grouped the operands.
    fn render(expr: &SecuredExpr) -> String {
        match expr {
            SecuredExpr::Atom(literal) => literal.clone(),
            SecuredExpr::Not(inner) => format!("!{}", render(inner)),
            SecuredExpr::And(lhs, rhs) => format!("({} & {})", render(lhs), render(rhs)),
            SecuredExpr::Or(lhs, rhs) => format!("({} | {})", render(lhs), render(rhs)),
        }
    }

    fn parse(src: &str) -> String {
        render(&syn::parse_str::<SecuredExpr>(src).unwrap())
    }

    #[test]
    fn and_binds_tighter_than_or() {
        assert_eq!(parse(r#""a" & "b" | "c""#), "((a & b) | c)");
        assert_eq!(parse(r#""a" | "b" & "c""#), "(a | (b & c))");
        assert_eq!(parse(r#""a" & "b" | "c" & "d""#), "((a & b) | (c & d))");
    }

    #[test]
    fn operators_are_left_associative() {
        assert_eq!(parse(r#""a" & "b" & "c""#), "((a & b) & c)");
        assert_eq!(parse(r#""a" | "b" | "c""#), "((a | b) | c)");
    }

    #[test]
    fn parentheses_override_precedence() {
        assert_eq!(parse(r#""a" & ("b" | "c")"#), "(a & (b | c))");
        assert_eq!(parse(r#"("a" | "b") & "c""#), "((a | b) & c)");
    }

    #[test]
    fn not_binds_tightest() {
        assert_eq!(parse(r#"!"a""#), "!a");
        assert_eq!(parse(r#"!"a" & "b""#), "(!a & b)");
        assert_eq!(parse(r#""a" & !"b""#), "(a & !b)");
        assert_eq!(parse(r#"!"a" | "b" & !"c""#), "(!a | (b & !c))");
        assert_eq!(parse(r#"!("a" | "b")"#), "!(a | b)");
        assert_eq!(parse(r#"!("a" & "b") | "c""#), "(!(a & b) | c)");
        assert_eq!(parse(r#"!!"a""#), "!!a");
        assert_eq!(parse(r#"!(!"a")"#), "!!a");
    }

    #[test]
    fn rejects_malformed_expressions() {
        for src in [
            r#""a" |"#,
            r#""a" "b""#,
            r#""a" || "b""#,
            r#"("a" | "b") "c""#,
            "a",
            "!",
            r#""a" !"#,
            r#""a" ! "b""#,
            r#"! & "a""#,
            r#"!= "a""#,
        ] {
            assert!(
                syn::parse_str::<SecuredExpr>(src).is_err(),
                "{src} should not parse"
            );
        }
    }
}
