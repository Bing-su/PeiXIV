use std::collections::BTreeMap;

use peixiv_codegen::layout::korean::KoreanLayouts;
use proc_macro2::{Ident, Literal};
use quote::quote;

use super::{bind, declaration};
use crate::module::Module;

pub(crate) fn bind_korean(
    profile: &KoreanLayouts,
) -> Result<(Module, BTreeMap<String, String>), String> {
    let mut upstream: Vec<_> = profile.upstream.structs().iter().collect();
    upstream.sort_by_key(|layout| &layout.r#type);
    let mut enums: Vec<_> = profile.upstream.enums().iter().collect();
    enums.sort_by_key(|layout| &layout.r#type);
    let shared = bind(&upstream, &enums);

    let mut regional = BTreeMap::new();
    for layout in &profile.structs {
        let name = layout.r#type.as_str();
        let rust_name = shared
            .struct_names
            .get(name)
            .ok_or_else(|| format!("missing native name for {name}"))?;
        let ident = syn::parse_str::<Ident>(rust_name).map_err(|err| format!("{name}: {err}"))?;
        let size = layout.size.ok_or_else(|| format!("{name} has no size"))?;
        regional.insert(name, (ident, size));
    }

    let mut items = quote! {
        //! Layouts for fields audited against the Korean executable.
        //! These projections describe existing objects in memory.
        //! Alignment is derived from the exposed Rust fields.
        pub use crate::native::*;
    };
    let mut alignments = BTreeMap::new();
    let mut dependencies = BTreeMap::new();
    let mut pending: Vec<_> = profile.structs.iter().collect();
    while !pending.is_empty() {
        let Some(index) = pending.iter().position(|layout| {
            layout.fields.iter().all(|field| {
                !regional.contains_key(field.r#type.as_str())
                    || alignments.contains_key(field.r#type.as_str())
            })
        }) else {
            return Err("Korean native layouts contain a cycle of embedded types".into());
        };
        let layout = pending.remove(index);
        let name = layout.r#type.as_str();
        let (ident, _) = regional
            .get(name)
            .ok_or_else(|| format!("missing regional type for {name}"))?;
        let (tokens, alignment) = declaration::projection(layout, ident, |field_type| {
            if let Some((ident, size)) = regional.get(field_type) {
                // Pointer fields can refer to types whose declaration is still pending.
                let alignment = alignments.get(field_type).copied().unwrap_or(1);
                return Some((quote! { #ident }, *size, alignment));
            }
            let (&key, ty) = shared.types.get_key_value(field_type)?;
            let ident = &ty.ident;
            dependencies.insert(key, ty.fingerprint);
            Some((quote! { crate::native::#ident }, ty.size, ty.alignment))
        })
        .map_err(|err| format!("{name}: {err}"))?;
        alignments.insert(name, alignment);
        items.extend(tokens);
    }

    for (name, expected) in dependencies {
        let message = format!("global native binding for {name} differs from the Korean audit");
        let expected = Literal::byte_string(&expected);
        items.extend(quote! {
            const _: () = assert!(
                matches!(crate::native::abi::fingerprint(#name), Some(#expected)),
                #message
            );
        });
    }

    let names = regional
        .into_iter()
        .map(|(name, (ident, _))| (name.to_owned(), ident.to_string()))
        .collect();
    let module = Module::new("native", quote! { pub }, items)
        .with_attributes(quote! { #[cfg(target_pointer_width = "64")] });
    Ok((module, names))
}
