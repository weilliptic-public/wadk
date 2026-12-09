use proc_macro2::Literal;
use quote::{format_ident, quote};
use syn::{Error, Expr, Fields, ItemStruct, Lit};

pub fn impl_event_macro(
    attr: proc_macro::TokenStream,
    input: ItemStruct,
) -> proc_macro::TokenStream {
    let publisher_address = match syn::parse::<Expr>(attr) {
        Ok(address) => address,
        Err(err) => return err.to_compile_error().into(),
    };
    let literal_address =
        matches!(&publisher_address, Expr::Lit(expr) if matches!(expr.lit, Lit::Str(_)));

    // A generated method cannot capture a local variable from the scope where
    // the struct is declared. For expressions, accept the address at construction
    // time; the local emit! macro evaluates the attribute at its call site.
    let (address_constant, address_parameter, address_value, emit_address) = if literal_address {
        (
            quote! {
                /// Address of the applet this event is published through.
                pub const PUBLISHER_ADDRESS: &'static str = #publisher_address;
            },
            quote! {},
            quote! { Self::PUBLISHER_ADDRESS.to_string() },
            quote! {},
        )
    } else {
        (
            quote! {},
            quote! { __weil_publisher_address: impl ::std::convert::Into<::std::string::String>, },
            quote! { __weil_publisher_address.into() },
            quote! { (#publisher_address).to_string(), },
        )
    };

    if !input.generics.params.is_empty() || input.generics.where_clause.is_some() {
        return Error::new_spanned(input.generics, "#[event] does not support generic structs")
            .to_compile_error()
            .into();
    }

    let Fields::Named(fields) = &input.fields else {
        return Error::new_spanned(input.ident, "#[event] requires a struct with named fields")
            .to_compile_error()
            .into();
    };

    let attrs = &input.attrs;
    let vis = &input.vis;
    let ident = &input.ident;
    let topic = Literal::string(&ident.to_string());
    let payload_ident = format_ident!("__{}Payload", ident);

    let mut original_fields = Vec::new();
    let mut field_names = Vec::new();
    let mut field_types = Vec::new();

    for field in fields.named.iter() {
        let Some(field_ident) = &field.ident else {
            return Error::new_spanned(field, "#[event] requires named fields")
                .to_compile_error()
                .into();
        };

        let field_attrs = &field.attrs;
        let field_vis = &field.vis;
        let field_ty = &field.ty;

        original_fields.push(quote! {
            #(#field_attrs)*
            #field_vis #field_ident: #field_ty
        });
        field_names.push(field_ident);
        field_types.push(field_ty);
    }

    quote! {
        #(#attrs)*
        #vis struct #ident {
            #(#original_fields,)*
            #[doc(hidden)]
            publisher_address: ::std::string::String,
        }

        impl #ident {
            /// Topic this event is published under (the struct's name).
            pub const TOPIC: &'static str = #topic;
            #address_constant

            /// Builds the event and makes sure its topic exists on the
            /// publisher applet.
            ///
            /// # Errors
            /// If the topic registration arguments cannot be serialized.
            pub fn new(#address_parameter #(#field_names: #field_types),*) -> ::std::result::Result<Self, ::std::string::String> {
                let __weil_publisher_address: ::std::string::String = #address_value;

                #[derive(::weil_rs::__private::serde::Serialize)]
                #[serde(crate = "::weil_rs::__private::serde")]
                struct CreateTopicArgs {
                    topic: ::std::string::String,
                    description: ::std::string::String,
                    retention_in_bytes: u64,
                }

                let create_topic_args = CreateTopicArgs {
                    topic: Self::TOPIC.to_string(),
                    description: Self::TOPIC.to_string(),
                    retention_in_bytes: ::weil_rs::event::DEFAULT_RETENTION_BYTES,
                };
                let create_topic_payload = ::weil_rs::__private::serde_json::to_string(&create_topic_args)
                    .map_err(|err| err.to_string())?;

                // `create_topic` fails when the topic already exists, which is
                // the normal case after the first event, so its result is not
                // an error here; a genuinely unreachable publisher surfaces
                // from `emit` instead.
                let _ = ::weil_rs::runtime::Runtime::call_contract::<()>(
                    __weil_publisher_address.clone(),
                    "create_topic".to_string(),
                    Some(create_topic_payload),
                );

                Ok(Self {
                    #(#field_names,)*
                    publisher_address: __weil_publisher_address,
                })
            }

            /// Address of the applet this event is published through.
            pub fn publisher_address(&self) -> &str {
                &self.publisher_address
            }

            /// Publishes this event and returns the publisher's receipt.
            ///
            /// # Errors
            /// If the event payload cannot be serialized, or the publisher
            /// applet rejects or cannot be reached.
            pub fn emit(&self) -> ::std::result::Result<::weil_rs::__private::serde_json::Value, ::std::string::String> {
                #[derive(::weil_rs::__private::serde::Serialize)]
                #[serde(crate = "::weil_rs::__private::serde")]
                struct #payload_ident<'a> {
                    #(#field_names: &'a #field_types,)*
                }

                #[derive(::weil_rs::__private::serde::Serialize)]
                #[serde(crate = "::weil_rs::__private::serde")]
                struct PublishArgs {
                    topic: ::std::string::String,
                    payload: ::std::string::String,
                }

                let payload = #payload_ident {
                    #(#field_names: &self.#field_names,)*
                };
                let serialized_payload = ::weil_rs::__private::serde_json::to_string(&payload)
                    .map_err(|err| err.to_string())?;
                let publish_args = PublishArgs {
                    topic: Self::TOPIC.to_string(),
                    payload: serialized_payload,
                };
                let publish_payload = ::weil_rs::__private::serde_json::to_string(&publish_args)
                    .map_err(|err| err.to_string())?;

                let receipt = ::weil_rs::runtime::Runtime::call_contract::<::weil_rs::__private::serde_json::Value>(
                    self.publisher_address.clone(),
                    "publish".to_string(),
                    Some(publish_payload),
                )
                .map_err(|err| format!("publishing `{}` failed: {}", Self::TOPIC, err))?;

                Ok(receipt)
            }
        }

        macro_rules! emit {
            ($event:ident($($field:ident $(: $value:expr)?),* $(,)?)) => {{
                match $event::new(#emit_address $(emit!(@value $field $($value)?)),*) {
                    Ok(event) => event.emit(),
                    Err(err) => Err(err),
                }
            }};
            (@value $field:ident $value:expr) => {
                $value
            };
            (@value $field:ident) => {
                $field
            };
        }
    }
    .into()
}
