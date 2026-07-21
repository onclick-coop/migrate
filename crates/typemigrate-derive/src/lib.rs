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
#[proc_macro_derive(
    Table,
    attributes(
        table,
        version,
        key,
        generation,
        root,
        unique,
        default,
        references,
        indexes,
        unique_index
    )
)]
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
    let mut generation: Option<GenerationDecl> = None;
    let mut is_root = false;
    let mut manual_indexes = false;
    let mut unique_index_groups: Vec<Vec<syn::Ident>> = Vec::new();
    for attr in &input.attrs {
        if attr.path().is_ident("indexes") {
            manual_indexes = true;
        } else if attr.path().is_ident("unique_index") {
            let fields = attr.parse_args_with(
                syn::punctuated::Punctuated::<syn::Ident, syn::Token![,]>::parse_separated_nonempty,
            )?;
            unique_index_groups.push(fields.into_iter().collect());
        } else if attr.path().is_ident("root") {
            is_root = true;
        } else if attr.path().is_ident("generation") {
            generation = Some(attr.parse_args()?);
        } else if attr.path().is_ident("table") {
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
    let version_id = version_id
        .map(|s| s.value())
        .unwrap_or_else(|| ident.to_string());

    // The generation witness label. Roots (`#[root]`) are generation 1
    // automatically; produced tables get theirs from `#[migration]` on the
    // producing Migrate impl (max of From + 1); the `#[generation(..)]`
    // forms cover manifest-style registration. Nothing here means the
    // derive emits only the projection and someone else must implement
    // `Generation` (a missing impl fails with a guiding diagnostic).
    if is_root && generation.is_some() {
        return Err(syn::Error::new_spanned(
            ident,
            "#[root] and #[generation(..)] are mutually exclusive: roots are generation 1 \
             automatically",
        ));
    }
    let origin = if is_root {
        quote! { ::typemigrate::Root }
    } else {
        quote! { ::typemigrate::Produced }
    };
    let generation_impl = match (&generation, is_root) {
        (_, true) => Some(quote! {
            impl ::typemigrate::Generation for #ident {
                const VALUE: u32 = 1;
            }
        }),
        (Some(GenerationDecl::Literal(lit)), _) => Some(quote! {
            impl ::typemigrate::Generation for #ident {
                const VALUE: u32 = #lit;
            }
        }),
        (Some(GenerationDecl::After(parent)), _) => Some(quote! {
            impl ::typemigrate::Generation for #ident {
                const VALUE: u32 = <#parent as ::typemigrate::Table>::GENERATION + 1;
            }
        }),
        (None, false) => None,
    };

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
        _ => {
            return Err(syn::Error::new_spanned(
                ident,
                "#[derive(Table)] requires a struct",
            ));
        }
    };

    // Markers implement the public `Column` trait with `type Table = <the
    // struct>`, so their visibility must match the struct's region — smaller
    // leaks nothing but breaks `Keyed` (its `type Key` names the marker,
    // E0446); larger leaks the struct. Markers sit one module deeper than
    // the struct, so relative visibilities must be rewritten one level up;
    // absolute ones pass through.
    let marker_vis: proc_macro2::TokenStream = match &input.vis {
        syn::Visibility::Inherited => quote!(pub(super)),
        syn::Visibility::Public(_) => quote!(pub),
        syn::Visibility::Restricted(restricted) => {
            let path = &restricted.path;
            if path.is_ident("crate") {
                quote!(pub(crate))
            } else if path.is_ident("super") {
                quote!(pub(in super::super))
            } else if path.is_ident("self") {
                quote!(pub(super))
            } else if path.segments.first().is_some_and(|s| s.ident == "crate") {
                // absolute path: valid at any module depth
                let vis = &input.vis;
                quote!(#vis)
            } else {
                return Err(syn::Error::new_spanned(
                    &input.vis,
                    "#[derive(Table)] supports pub, pub(crate), pub(super), pub(self), \
                     private, or absolute pub(in crate::...) visibilities",
                ));
            }
        }
    };

    let key_count = fields
        .iter()
        .filter(|f| f.attrs.iter().any(|a| a.path().is_ident("key")))
        .count();
    let mut column_defs = Vec::new();
    let mut markers = Vec::new();
    let mut decoders = Vec::new();
    let mut binders = Vec::new();
    let mut field_types = Vec::new();
    for field in fields {
        let field_ident = field.ident.as_ref().expect("named field");
        let column_name = field_ident.to_string();
        let ty = &field.ty;
        let is_key = field.attrs.iter().any(|a| a.path().is_ident("key"));
        let is_unique = field.attrs.iter().any(|a| a.path().is_ident("unique"));
        let mut default_decl: Option<DefaultDecl> = None;
        let mut references: Option<syn::Type> = None;
        for attr in &field.attrs {
            if attr.path().is_ident("default") {
                default_decl = Some(attr.parse_args()?);
            } else if attr.path().is_ident("references") {
                references = Some(attr.parse_args()?);
            }
        }
        if is_key && is_unique {
            return Err(syn::Error::new_spanned(
                field_ident,
                "#[key] + #[unique] is redundant: PRIMARY KEY is already unique",
            ));
        }
        if is_key && default_decl.is_some() {
            return Err(syn::Error::new_spanned(
                field_ident,
                "#[default] on a #[key] field needs identity/sequence support (the swap must \
                 resync sequences) — not yet implemented",
            ));
        }
        if is_unique && is_option(ty) {
            return Err(syn::Error::new_spanned(
                field_ident,
                "#[unique] on an Option field is unsupported: Postgres UNIQUE permits duplicate \
                 NULLs, which would hollow the type-level uniqueness evidence (NULLS NOT \
                 DISTINCT support may lift this later)",
            ));
        }
        decoders.push(quote! {
            #field_ident: <#ty as ::typemigrate::FromColumn<TmB>>::from_column(row, #column_name)?
        });
        binders.push(quote! {
            ::typemigrate::ToColumn::<TmB>::to_column(&self.#field_ident, writer)?;
        });
        field_types.push(ty.clone());

        // Rust values, not SQL: rendering (incl. quoting) happens in the
        // backend; the value's type is const-checked against the column's
        // SqlKind below, so a mismatched default fails at cargo check.
        let (default_tokens, default_kind_check) = match &default_decl {
            None => (quote! { ::core::option::Option::None }, None),
            Some(decl) => {
                let (value, allowed) = match decl {
                    DefaultDecl::Int(lit) => (
                        quote! { ::typemigrate::ColumnDefault::Value(::typemigrate::SqlValue::Int(#lit)) },
                        Some(
                            quote! { ::typemigrate::SqlKind::BigInt | ::typemigrate::SqlKind::Integer },
                        ),
                    ),
                    DefaultDecl::Float(lit) => (
                        quote! { ::typemigrate::ColumnDefault::Value(::typemigrate::SqlValue::Float(#lit)) },
                        Some(quote! { ::typemigrate::SqlKind::DoublePrecision }),
                    ),
                    DefaultDecl::Text(lit) => (
                        quote! { ::typemigrate::ColumnDefault::Value(::typemigrate::SqlValue::Text(#lit)) },
                        Some(quote! { ::typemigrate::SqlKind::Text }),
                    ),
                    DefaultDecl::Bool(lit) => (
                        quote! { ::typemigrate::ColumnDefault::Value(::typemigrate::SqlValue::Bool(#lit)) },
                        Some(quote! { ::typemigrate::SqlKind::Boolean }),
                    ),
                    DefaultDecl::Now => (
                        quote! { ::typemigrate::ColumnDefault::Now },
                        Some(quote! { ::typemigrate::SqlKind::TimestampTz }),
                    ),
                    DefaultDecl::Raw(lit) => {
                        (quote! { ::typemigrate::ColumnDefault::Raw(#lit) }, None)
                    }
                };
                let check = allowed.map(|kinds| {
                    quote! {
                        const _: () = assert!(
                            matches!(<#ty as ::typemigrate::AsSqlKind>::KIND, #kinds),
                            "#[default(..)] value type does not match the column's SQL type"
                        );
                    }
                });
                (quote! { ::core::option::Option::Some(#value) }, check)
            }
        };
        if let Some(check) = default_kind_check {
            markers.push(check);
        }
        let references_tokens = match &references {
            Some(parent) => quote! {
                ::core::option::Option::Some((
                    <#parent as ::typemigrate::Table>::NAME,
                    <<#parent as ::typemigrate::Keyed>::Key as ::typemigrate::Column>::NAME,
                ))
            },
            None => quote! { ::core::option::Option::None },
        };
        column_defs.push(quote! {
            ::typemigrate::ColumnDef {
                name: #column_name,
                kind: <#ty as ::typemigrate::AsSqlKind>::KIND,
                nullable: <#ty as ::typemigrate::AsSqlKind>::NULLABLE,
                primary_key: #is_key,
                default: #default_tokens,
                unique: #is_unique,
                references: #references_tokens,
            }
        });
        // A SINGLE #[key] (or #[unique]) makes the column unique; a
        // composite key deliberately does NOT — no column of it is unique
        // alone, and false per-column evidence would silently break
        // merge-join group boundaries. The tuple's Unique is emitted with
        // the Keyed impl instead.
        let unique_marker = (is_unique || (is_key && key_count == 1)).then(|| {
            quote! { impl ::typemigrate::Unique for #field_ident {} }
        });
        let references_marker = references.as_ref().map(|parent| {
            // Same token emits the REFERENCES constraint and the evidence
            // the GroupedFk join shape consumes.
            quote! { impl ::typemigrate::References<#parent> for #field_ident {} }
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
            // The single-column ColumnSet/KeyDecode, emitted per marker
            // rather than blanketed over `Column` — coherence must assume a
            // downstream tuple could implement Column, so a blanket would
            // conflict with the crate's tuple impls.
            impl ::typemigrate::ColumnSet for #field_ident {
                type Table = #ident;
                type SqlType = #ty;
                const COLUMNS: &'static [&'static str] = &[#column_name];
            }
            impl<TmB: ::typemigrate::Backend> ::typemigrate::KeyDecode<TmB> for #field_ident
            where
                #ty: ::typemigrate::FromColumn<TmB>,
            {
                fn decode_key(
                    row: &<TmB as ::typemigrate::Backend>::Row<'_>,
                ) -> ::std::result::Result<#ty, ::typemigrate::MigrateError> {
                    <#ty as ::typemigrate::FromColumn<TmB>>::from_column(row, #column_name)
                }
            }
            #unique_marker
            #references_marker
        });
    }

    let key_fields: Vec<_> = fields
        .iter()
        .filter(|f| f.attrs.iter().any(|a| a.path().is_ident("key")))
        .collect();
    // A nullable key would emit a nullable column that Postgres silently
    // forces NOT NULL under PRIMARY KEY — the struct could then hold a None
    // the database refuses at write time. (For composite keys this is also
    // what licenses the NonNull bound on the marker tuple.)
    for f in &key_fields {
        if is_option(&f.ty) {
            return Err(syn::Error::new_spanned(
                &f.ty,
                "#[key] fields cannot be Option: a primary key is NOT NULL",
            ));
        }
    }

    let marker_mod = format_ident!("{}", to_snake_case(&ident.to_string()));
    let vis = &input.vis;

    // The designated-key trait: `Key: ColumnSet + Unique` makes "the key is
    // a unique column set" structural. A composite key's `Key` is the tuple
    // of markers, whose Unique evidence is emitted HERE (the tuple is
    // unique; its columns are not).
    let keyed_impl = match key_fields.len() {
        0 => None,
        1 => {
            let key_ident = key_fields[0].ident.as_ref().expect("named field");
            Some(quote! {
                impl ::typemigrate::Keyed for #ident {
                    type Key = #marker_mod::#key_ident;
                }
            })
        }
        _ => {
            let key_idents: Vec<_> = key_fields
                .iter()
                .map(|f| f.ident.as_ref().expect("named field"))
                .collect();
            // The tuple's Unique evidence flows through the UniqueColumns
            // witness emitted alongside (tuples are always foreign under
            // the orphan rules, so Unique itself cannot be emitted here).
            Some(quote! {
                impl ::typemigrate::Keyed for #ident {
                    type Key = (#(#marker_mod::#key_idents),*);
                }
            })
        }
    };

    // ---- indexes ----
    if manual_indexes && !unique_index_groups.is_empty() {
        return Err(syn::Error::new_spanned(
            ident,
            "#[indexes] (manual TableIndexes impl) and #[unique_index(..)] cannot be combined: \
             add an `IndexDef::unique` entry to your TableIndexes impl and write the matching \
             `impl UniqueColumns<..>` yourself",
        ));
    }
    for group in &unique_index_groups {
        if group.len() < 2 {
            return Err(syn::Error::new_spanned(
                &group[0],
                "#[unique_index] is for composite indexes: a single-column unique is \
                 #[unique] on the field",
            ));
        }
        for name in group {
            let Some(field) = fields.iter().find(|f| f.ident.as_ref() == Some(name)) else {
                return Err(syn::Error::new_spanned(
                    name,
                    format!("#[unique_index] names unknown field `{name}`"),
                ));
            };
            if is_option(&field.ty) {
                return Err(syn::Error::new_spanned(
                    name,
                    "#[unique_index] fields cannot be Option: composite column sets are \
                     non-null (and UNIQUE over NULLs would hollow the evidence)",
                ));
            }
        }
    }
    // One token, two channels: each #[unique_index] group emits the DDL
    // entry AND the UniqueColumns witness (which grants the marker tuple
    // its Unique evidence) — they cannot drift.
    let unique_witnesses = unique_index_groups.iter().map(|group| {
        quote! {
            impl ::typemigrate::UniqueColumns<(#(#marker_mod::#group),*)> for #ident {}
        }
    });
    let composite_key_witness = (key_fields.len() > 1).then(|| {
        let key_idents: Vec<_> = key_fields
            .iter()
            .map(|f| f.ident.as_ref().expect("named field"))
            .collect();
        quote! {
            impl ::typemigrate::UniqueColumns<(#(#marker_mod::#key_idents),*)> for #ident {}
        }
    });
    let indexes_impl = (!manual_indexes).then(|| {
        let entries = unique_index_groups.iter().map(|group| {
            quote! {
                ::typemigrate::IndexDef::unique::<#ident, (#(#marker_mod::#group),*)>()
            }
        });
        quote! {
            impl ::typemigrate::TableIndexes for #ident {
                const INDEXES: &'static [::typemigrate::IndexDef] = &[ #(#entries),* ];
            }
        }
    });

    Ok(quote! {
        #generation_impl
        #indexes_impl
        #(#unique_witnesses)*
        #composite_key_witness

        impl ::typemigrate::Table for #ident {
            type Origin = #origin;
            const NAME: &'static str = #table_name;
            const VERSION_ID: &'static str = #version_id;
            const GENERATION: u32 = <#ident as ::typemigrate::Generation>::VALUE;
            fn schema() -> ::typemigrate::Schema {
                ::typemigrate::Schema {
                    table: #table_name,
                    columns: ::std::vec![ #(#column_defs),* ],
                    indexes: <#ident as ::typemigrate::TableIndexes>::INDEXES,
                }
            }
        }

        impl ::typemigrate::Source for #ident {
            const MIN_GENERATION: u32 = <#ident as ::typemigrate::Table>::GENERATION;
            const MAX_GENERATION: u32 = <#ident as ::typemigrate::Table>::GENERATION;
            const TABLES: &'static [::typemigrate::TableRef] =
                &[::typemigrate::table_ref::<#ident>()];
            fn schemas() -> ::std::vec::Vec<fn() -> ::typemigrate::Schema> {
                ::std::vec![<#ident as ::typemigrate::Table>::schema]
            }
        }

        // ONE generic codec impl per direction; per-field bounds resolve
        // through whichever backend's FromColumn/ToColumn blanket is in
        // scope, so backends added later need no derive changes.
        impl<TmB: ::typemigrate::Backend> ::typemigrate::FromRow<TmB> for #ident
        where
            #(#field_types: ::typemigrate::FromColumn<TmB>,)*
        {
            fn from_row(
                row: &<TmB as ::typemigrate::Backend>::Row<'_>,
            ) -> ::std::result::Result<Self, ::typemigrate::MigrateError> {
                ::std::result::Result::Ok(Self { #(#decoders),* })
            }
        }

        impl<TmB: ::typemigrate::Backend> ::typemigrate::ToRow<TmB> for #ident
        where
            #(#field_types: ::typemigrate::ToColumn<TmB>,)*
        {
            fn bind_row<'tm>(
                &'tm self,
                writer: &mut <TmB as ::typemigrate::Backend>::RowWriter<'tm>,
            ) -> ::std::result::Result<(), ::typemigrate::MigrateError> {
                #(#binders)*
                ::std::result::Result::Ok(())
            }
        }

        #keyed_impl

        /// Column markers for join declarations, emitted by `#[derive(Table)]`.
        #vis mod #marker_mod {
            use super::*;
            #(#markers)*
        }
    })
}

/// `#[default(0)]`, `#[default("text")]`, `#[default(true)]`,
/// `#[default(1.5)]`, `#[default(now)]`, or
/// `#[default(raw = "backend-specific sql")]`.
enum DefaultDecl {
    Int(syn::LitInt),
    Float(syn::LitFloat),
    Text(syn::LitStr),
    Bool(syn::LitBool),
    Now,
    Raw(syn::LitStr),
}

impl syn::parse::Parse for DefaultDecl {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        if input.peek(syn::LitInt) {
            return Ok(Self::Int(input.parse()?));
        }
        if input.peek(syn::LitFloat) {
            return Ok(Self::Float(input.parse()?));
        }
        if input.peek(syn::LitStr) {
            return Ok(Self::Text(input.parse()?));
        }
        if input.peek(syn::LitBool) {
            return Ok(Self::Bool(input.parse()?));
        }
        let ident: syn::Ident = input.parse()?;
        if ident == "now" {
            return Ok(Self::Now);
        }
        if ident == "raw" {
            input.parse::<syn::Token![=]>()?;
            return Ok(Self::Raw(input.parse()?));
        }
        Err(syn::Error::new_spanned(
            ident,
            "expected a literal (#[default(0)], #[default(\"text\")], #[default(true)]), \
             `now`, or `raw = \"...\"`",
        ))
    }
}

/// `#[generation(3)]` or `#[generation(after = UserV2)]`.
enum GenerationDecl {
    Literal(syn::LitInt),
    After(Box<syn::Type>),
}

impl syn::parse::Parse for GenerationDecl {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        if input.peek(syn::LitInt) {
            return Ok(Self::Literal(input.parse()?));
        }
        let ident: syn::Ident = input.parse()?;
        if ident != "after" {
            return Err(syn::Error::new_spanned(
                ident,
                "expected #[generation(n)] or #[generation(after = Type)]",
            ));
        }
        input.parse::<syn::Token![=]>()?;
        Ok(Self::After(Box::new(input.parse()?)))
    }
}

fn is_option(ty: &syn::Type) -> bool {
    if let syn::Type::Path(path) = ty
        && let Some(segment) = path.path.segments.last()
    {
        segment.ident == "Option"
    } else {
        false
    }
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

/// Marks a `Migrate`/`MigrateDown` impl block as a migration edge: expands to
/// the impl unchanged plus an `inventory::submit!` of a type-erased edge
/// factory, so writing the impl IS the registration
/// (`MigrationGraph::from_registry` collects everything linked in).
///
/// Edge color is derived from which trait the block implements — `Migrate` =
/// forward, `MigrateDown` = reverse — so the attribute takes no arguments.
/// The explicit `migrations![...]` list remains as the fallback for
/// platforms without linker-section support.
#[proc_macro_attribute]
pub fn migration(attr: TokenStream, item: TokenStream) -> TokenStream {
    let item = parse_macro_input!(item as syn::ItemImpl);
    match expand_migration(attr, &item) {
        // Emit the impl either way so a registration error doesn't cascade
        // into "trait not implemented" noise.
        Ok(submit) => quote! { #item #submit }.into(),
        Err(err) => {
            let err = err.to_compile_error();
            quote! { #item #err }.into()
        }
    }
}

fn expand_migration(
    attr: TokenStream,
    item: &syn::ItemImpl,
) -> syn::Result<proc_macro2::TokenStream> {
    if !attr.is_empty() {
        return Err(syn::Error::new_spanned(
            &item.self_ty,
            "#[migration] takes no arguments: edge color is derived from the implemented trait \
             (Migrate = forward, MigrateDown = reverse)",
        ));
    }
    let Some((_, trait_path, _)) = &item.trait_ else {
        return Err(syn::Error::new_spanned(
            &item.self_ty,
            "#[migration] must be on an `impl Migrate for ...` or `impl MigrateDown for ...` \
             block, not an inherent impl",
        ));
    };
    if !item.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &item.generics,
            "#[migration] impls cannot be generic: an edge registers one concrete version struct",
        ));
    }
    let self_ty = &item.self_ty;
    let trait_ident = &trait_path
        .segments
        .last()
        .expect("non-empty trait path")
        .ident;
    let (constructor, witness) = match trait_ident.to_string().as_str() {
        // The generation witness: strict monotonicity along every edge,
        // asserted per impl at compile time — version-level cycles become
        // unrepresentable in the build, with no global view needed. The
        // numbers are a checked witness, not a trusted claim: no assignment
        // can make a cycle compile.
        "Migrate" => (
            quote!(forward),
            quote! {
                // Writing the migration IS declaring the generation:
                // max(From generations) + 1. (A root attribute plus this is
                // a coherence error — over-specification; a derivation cycle
                // is a cyclic constant, rejected by rustc.)
                impl ::typemigrate::Generation for #self_ty {
                    const VALUE: u32 = <<#self_ty as ::typemigrate::Migrate>::From
                        as ::typemigrate::Source>::MAX_GENERATION + 1;
                }
                // Vacuous for the derived value above, but it cross-checks
                // explicitly declared generations that have gone stale.
                const _: () = assert!(
                    <#self_ty as ::typemigrate::Table>::GENERATION
                        > <<#self_ty as ::typemigrate::Migrate>::From
                            as ::typemigrate::Source>::MAX_GENERATION,
                    "generation witness violated: a forward migration's target GENERATION must \
                     be greater than every source's"
                );
            },
        ),
        "MigrateDown" => (
            quote!(reverse),
            quote! {
                const _: () = assert!(
                    <#self_ty as ::typemigrate::Table>::GENERATION
                        < <<#self_ty as ::typemigrate::MigrateDown>::From
                            as ::typemigrate::Source>::MIN_GENERATION,
                    "generation witness violated: a reverse migration's target GENERATION must \
                     be less than every source's"
                );
            },
        ),
        other => {
            return Err(syn::Error::new_spanned(
                trait_path,
                format!("#[migration] expects an impl of Migrate or MigrateDown, found `{other}`"),
            ));
        }
    };
    // Hash of the impl's tokens (formatting-insensitive: token streams
    // stringify canonically, and comments aren't tokens). NOT identity —
    // the ledger uses it only to warn about post-application edits.
    let code_hash = {
        use quote::ToTokens;
        format!(
            "{:016x}",
            fnv1a64(item.to_token_stream().to_string().as_bytes())
        )
    };

    Ok(quote! {
        #witness
        ::typemigrate::inventory::submit! {
            ::typemigrate::RegisteredEdge({
                fn build() -> ::typemigrate::MigrationEdge {
                    let mut edge = ::typemigrate::MigrationEdge::#constructor::<#self_ty>();
                    edge.code_hash = #code_hash;
                    edge
                }
                build
            })
        }
    })
}

/// FNV-1a 64 (same construction as the runtime ledger's step-id hash):
/// stable across processes/platforms/releases, which persisted hashes need.
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
