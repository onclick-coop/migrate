//! Proc macros for typemigrate: `#[derive(Table)]` and `#[migration]`.

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{Data, DeriveInput, Fields, LitStr, parse_macro_input};

/// Derives `typemigrate::Table` (plus `Source` and per-column marker types)
/// for a versioned table struct.
///
/// Attributes:
/// - `#[table = "users"]` — physical table name (required)
/// - `#[version(id = "users_v3")]` — override the struct-name-derived ledger
///   identity (protects history against struct renames)
/// - `#[key]` on a field — primary key
/// - `Option<T>` fields — nullable columns
///
/// Column markers are emitted into a module named after the struct in
/// snake_case (e.g. `UserV3` -> `user_v3::id`) for use in join declarations
/// (`type On = Eq<user_v3::id, address::user_id>`).
#[proc_macro_derive(Table, attributes(table, version, key))]
pub fn derive_table(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_table(&input) {
        Ok(tokens) => tokens.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand_table(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let ident = &input.ident;

    if !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &input.generics,
            "#[derive(Table)] does not support generic structs",
        ));
    }

    let mut table_name: Option<LitStr> = None;
    let mut version_id: Option<LitStr> = None;
    for attr in &input.attrs {
        if attr.path().is_ident("table") {
            if let syn::Meta::NameValue(nv) = &attr.meta
                && let syn::Expr::Lit(lit) = &nv.value
                && let syn::Lit::Str(s) = &lit.lit
            {
                table_name = Some(s.clone());
            } else {
                return Err(syn::Error::new_spanned(attr, "expected #[table = \"...\"]"));
            }
        } else if attr.path().is_ident("version") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("id") {
                    version_id = Some(meta.value()?.parse()?);
                    Ok(())
                } else {
                    Err(meta.error("expected #[version(id = \"...\")]"))
                }
            })?;
        }
    }
    let table_name = table_name
        .ok_or_else(|| syn::Error::new_spanned(ident, "missing #[table = \"...\"] attribute"))?;
    let version_id = version_id.map(|s| s.value()).unwrap_or_else(|| ident.to_string());

    let fields = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(named) => &named.named,
            _ => {
                return Err(syn::Error::new_spanned(
                    ident,
                    "#[derive(Table)] requires named fields",
                ));
            }
        },
        _ => return Err(syn::Error::new_spanned(ident, "#[derive(Table)] requires a struct")),
    };

    // Markers implement the public `Column` trait with `type Table = <the
    // struct>`, so their visibility must not exceed the struct's or the impl
    // leaks a private type (E0446). The marker module mirrors the struct's
    // visibility; the markers inside sit one module deeper, so a private
    // struct's markers become `pub(super)` (the same visibility region).
    // `pub(super)`/`pub(in ...)` structs would need path rewriting — not
    // supported yet.
    let marker_vis: proc_macro2::TokenStream = match &input.vis {
        syn::Visibility::Inherited => quote!(pub(super)),
        other => quote!(#other),
    };

    let mut column_defs = Vec::new();
    let mut markers = Vec::new();
    let mut decoders = Vec::new();
    let mut value_refs = Vec::new();
    for field in fields {
        let field_ident = field.ident.as_ref().expect("named field");
        let column_name = field_ident.to_string();
        let ty = &field.ty;
        let is_key = field.attrs.iter().any(|a| a.path().is_ident("key"));
        decoders.push(quote! { #field_ident: row.try_get(#column_name)? });
        value_refs.push(quote! { &self.#field_ident });

        column_defs.push(quote! {
            ::typemigrate::ColumnDef {
                name: #column_name,
                kind: <#ty as ::typemigrate::AsSqlKind>::KIND,
                nullable: <#ty as ::typemigrate::AsSqlKind>::NULLABLE,
                primary_key: #is_key,
            }
        });
        markers.push(quote! {
            #[allow(non_camel_case_types)]
            #[derive(Debug, Clone, Copy)]
            #marker_vis struct #field_ident;
            impl ::typemigrate::Column for #field_ident {
                type Table = #ident;
                type SqlType = #ty;
                const NAME: &'static str = #column_name;
            }
        });
    }

    let marker_mod = format_ident!("{}", to_snake_case(&ident.to_string()));
    let vis = &input.vis;

    Ok(quote! {
        impl ::typemigrate::Table for #ident {
            const NAME: &'static str = #table_name;
            const VERSION_ID: &'static str = #version_id;
            fn schema() -> ::typemigrate::Schema {
                ::typemigrate::Schema {
                    table: #table_name,
                    columns: ::std::vec![ #(#column_defs),* ],
                }
            }
        }

        impl ::typemigrate::Source for #ident {
            fn tables() -> ::std::vec::Vec<::typemigrate::TableRef> {
                ::std::vec![::typemigrate::table_ref::<#ident>()]
            }
            fn schemas() -> ::std::vec::Vec<fn() -> ::typemigrate::Schema> {
                ::std::vec![<#ident as ::typemigrate::Table>::schema]
            }
        }

        impl ::typemigrate::FromRow for #ident {
            fn from_row(row: &::typemigrate::postgres::Row) -> ::std::result::Result<Self, ::typemigrate::MigrateError> {
                ::std::result::Result::Ok(Self { #(#decoders),* })
            }
        }

        impl ::typemigrate::ToRow for #ident {
            fn values(&self) -> ::std::vec::Vec<&(dyn ::typemigrate::postgres::types::ToSql + ::std::marker::Sync)> {
                ::std::vec![ #(#value_refs),* ]
            }
        }

        impl ::typemigrate::FetchRows for #ident {
            fn open(
                cx: &mut ::typemigrate::StepContext<'_, '_>,
                cursor: &str,
            ) -> ::std::result::Result<(), ::typemigrate::MigrateError> {
                ::typemigrate::open_single_source::<#ident>(cx, cursor)
            }
            fn fetch_chunk(
                cx: &mut ::typemigrate::StepContext<'_, '_>,
                cursor: &str,
            ) -> ::std::result::Result<::std::vec::Vec<Self>, ::typemigrate::MigrateError> {
                ::typemigrate::fetch_single_source_chunk::<#ident>(cx, cursor)
            }
        }

        /// Column markers for join declarations, emitted by `#[derive(Table)]`.
        #vis mod #marker_mod {
            use super::*;
            #(#markers)*
        }
    })
}

fn to_snake_case(s: &str) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i != 0 && !out.ends_with('_') {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// Marks a `Migrate`/`MigrateDown` impl block as a migration edge.
///
/// Currently a pass-through: edges are registered explicitly via the
/// `migrations![...]` macro.
// TODO(v1): expand to an `inventory::submit!` of the type-erased
// `MigrationEdge` so registration is fully automatic (edge color is derived
// from which trait the block implements).
#[proc_macro_attribute]
pub fn migration(_attr: TokenStream, item: TokenStream) -> TokenStream {
    item
}
