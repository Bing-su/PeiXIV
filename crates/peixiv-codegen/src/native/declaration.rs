use std::collections::HashSet;

use heck::{ToShoutySnakeCase, ToSnakeCase};
use peixiv_codegen::layout::{EnumLayout, FieldLayout, StructLayout};
use proc_macro2::{Ident, Literal, Span, TokenStream};
use quote::{format_ident, quote};

pub(super) fn structure(
    layout: &StructLayout,
    name: &Ident,
    resolve_enum: impl Fn(&str) -> Option<(TokenStream, u32)>,
) -> Result<(TokenStream, u32), String> {
    if layout.r#union
        || layout.vtable_size.is_some()
        || layout.virtual_functions.is_some()
        || layout.fields.is_empty()
    {
        return Err("only nonempty structs without a vtable or union are supported".into());
    }
    let fields = layout.fields.iter().map(|field| {
        if field.base {
            return Err(format!(
                "field {}: base classes are not supported",
                field.name
            ));
        }
        field_type(field, &mut |name| {
            let (ty, width) = resolve_enum(name)?;
            Some((ty, width, width))
        })
        .map(|resolved| (field, resolved))
        .map_err(|err| format!("field {}: {err}", field.name))
    });
    let size = layout.size.ok_or("missing structure size")?;
    emit_structure(name, size, fields.collect::<Result<_, _>>()?)
}

pub(super) fn projection(
    layout: &StructLayout,
    name: &Ident,
    mut resolve: impl FnMut(&str) -> Option<NativeFieldType>,
) -> Result<(TokenStream, u32), String> {
    let size = layout.size.ok_or("missing structure size")?;
    if layout.r#union {
        return Err("regional native projections only support structs".into());
    }
    let fields = layout
        .fields
        .iter()
        .filter_map(|field| {
            field_type(field, &mut resolve)
                .ok()
                .map(|resolved| (field, resolved))
        })
        .collect();
    emit_structure(name, size, fields)
}

type NativeFieldType = (TokenStream, u32, u32);

fn emit_structure(
    name: &Ident,
    size: u32,
    mut fields: Vec<(&FieldLayout, NativeFieldType)>,
) -> Result<(TokenStream, u32), String> {
    fields.sort_by_key(|(field, _)| field.offset);

    let mut names = HashSet::new();
    let mut members = TokenStream::new();
    let mut checks = TokenStream::new();
    let mut end = 0;
    let mut alignment = 1;

    for (field, (ty, width, align)) in fields {
        let field_name = rust_ident(&field.name.to_snake_case())?;
        if !names.insert(field_name.to_string()) {
            return Err(format!("duplicate Rust field name {field_name}"));
        }

        let offset = field.offset;
        if offset < end || !offset.is_multiple_of(align) {
            return Err(format!(
                "field {} has an overlapping or misaligned offset {offset:#x}",
                field.name
            ));
        }
        members.extend(padding(end, offset));
        members.extend(quote! { pub #field_name: #ty, });
        let offset_on_target = offset as usize;
        checks.extend(quote! {
            assert!(core::mem::offset_of!(#name, #field_name) == #offset_on_target);
        });

        end = offset.checked_add(width).ok_or("field end overflows u32")?;
        alignment = alignment.max(align);
    }

    if end > size || !size.is_multiple_of(alignment) {
        return Err(format!("fields cannot fit declared size {size:#x}"));
    }
    members.extend(padding(end, size));
    let size = size as usize;
    let alignment_on_target = alignment as usize;

    Ok((
        quote! {
            #[repr(C)]
            pub struct #name {
                #members
            }

            const _: () = {
                assert!(core::mem::size_of::<#name>() == #size);
                assert!(core::mem::align_of::<#name>() == #alignment_on_target);
                #checks
            };
        },
        alignment,
    ))
}

fn field_type(
    field: &FieldLayout,
    resolve_type: &mut impl FnMut(&str) -> Option<NativeFieldType>,
) -> Result<NativeFieldType, String> {
    if !field.bits.is_empty() || field.return_type.is_some() || field.parameters.is_some() {
        return Err("bitfields and function pointers are not supported".into());
    }

    let mut resolve = |name| {
        resolve_type(name).map_or_else(
            || primitive_type(name).map(|(ty, width)| (ty, width, width)),
            Ok,
        )
    };
    let (ty, width, alignment) = match field.r#type.strip_suffix('*') {
        Some("void") => (quote! { *mut core::ffi::c_void }, 8, 8),
        Some(pointee) => {
            let (ty, _, _) = resolve(pointee.trim_end())?;
            (quote! { *mut #ty }, 8, 8)
        }
        None => resolve(&field.r#type)?,
    };

    let Some(count) = field.size else {
        return Ok((ty, width, alignment));
    };
    let array_width = width.checked_mul(count).ok_or("array size overflows u32")?;
    let count = count as usize;
    Ok((quote! { [#ty; #count] }, array_width, alignment))
}

fn primitive_type(name: &str) -> Result<(TokenStream, u32), String> {
    if let Some((ty, width, _)) = integer_type(name) {
        return Ok((quote! { #ty }, width));
    }
    Ok(match name {
        "char" => (quote! { core::ffi::c_char }, 1),
        "float" => (quote! { f32 }, 4),
        "double" => (quote! { f64 }, 8),
        _ => return Err(format!("unsupported native type {name}")),
    })
}

fn integer_type(name: &str) -> Option<(Ident, u32, bool)> {
    let (ty, width, signed) = match name {
        "byte" | "unsigned __int8" => ("u8", 1, false),
        "sbyte" | "__int8" => ("i8", 1, true),
        "unsigned __int16" => ("u16", 2, false),
        "__int16" => ("i16", 2, true),
        "unsigned int" => ("u32", 4, false),
        "int" => ("i32", 4, true),
        "unsigned __int64" => ("u64", 8, false),
        "__int64" => ("i64", 8, true),
        _ => return None,
    };
    Some((format_ident!("{ty}"), width, signed))
}

pub(super) fn enumeration(layout: &EnumLayout, name: &Ident) -> Option<(TokenStream, u32)> {
    let (underlying, width, signed) = integer_type(&layout.underlying)?;
    let limit = 1_i128 << (width * 8 - u32::from(signed));
    let minimum = if signed { -limit } else { 0 };
    let range = minimum..limit;
    let mut names = HashSet::new();
    let mut constants = TokenStream::new();

    for (member, &value) in &layout.values {
        if !range.contains(&value) {
            return None;
        }
        let mut base = member.to_shouty_snake_case();
        if syn::parse_str::<Ident>(&base).is_err() {
            base = format!("VALUE_{base}");
        }
        let mut unique = base.clone();
        let mut suffix = 2;
        while !names.insert(unique.clone()) {
            unique = format!("{base}_{suffix}");
            suffix += 1;
        }
        let ident = syn::parse_str::<Ident>(&unique).ok()?;
        let value = Literal::i128_unsuffixed(value);
        constants.extend(quote! { pub const #ident: Self = Self(#value); });
    }

    Some((
        quote! {
            #[repr(transparent)]
            #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
            pub struct #name(pub #underlying);

            impl #name {
                #constants
            }
        },
        width,
    ))
}

fn padding(from: u32, to: u32) -> TokenStream {
    if from == to {
        return TokenStream::new();
    }
    let name = format_ident!("_padding_{from:x}", span = Span::call_site());
    let bytes = (to - from) as usize;
    quote! { #name: [core::mem::MaybeUninit<u8>; #bytes], }
}

fn rust_ident(name: &str) -> Result<Ident, String> {
    syn::parse_str(name)
        .or_else(|_| syn::parse_str(&format!("r#{name}")))
        .map_err(|err| format!("invalid Rust identifier {name:?}: {err}"))
}

#[cfg(test)]
mod tests {
    use peixiv_codegen::layout::LayoutCatalog;

    use super::{rust_ident, structure};

    fn generate(fields: &str) -> Result<String, String> {
        let yaml = format!(
            "structs:\n- type: Example::DataChunk\n  name: DataChunk\n  size: 16\n  fields:\n{fields}"
        );
        let catalog = LayoutCatalog::from_yaml(yaml.as_bytes()).map_err(|err| err.to_string())?;
        let layout = catalog.structs().first().ok_or("missing fixture")?;
        let name = rust_ident(&layout.name)?;
        structure(layout, &name, |_| None).map(|(tokens, _)| tokens.to_string())
    }

    #[test]
    fn emits_typed_fields_padding_and_layout_checks() {
        let output = generate(
            "  - {type: byte*, name: Data, offset: 0}\n  - {type: unsigned int, name: Size, offset: 8}\n",
        )
        .unwrap();

        assert!(output.contains("pub data : * mut u8"));
        assert!(output.contains("pub size : u32"));
        assert!(output.contains("_padding_c"));
        assert!(output.contains("offset_of ! (DataChunk , size) == 8usize"));
        assert!(output.contains("size_of :: < DataChunk > () == 16usize"));
    }

    #[test]
    fn rejects_duplicate_field_names_after_case_conversion() {
        let error = generate(
            "  - {type: int, name: DataSize, offset: 0}\n  - {type: int, name: data_size, offset: 4}\n",
        )
        .unwrap_err();

        assert_eq!(error, "duplicate Rust field name data_size");
    }

    #[test]
    fn rejects_overlapping_fields() {
        let error = generate(
            "  - {type: '__int64', name: First, offset: 0}\n  - {type: int, name: Second, offset: 4}\n",
        )
        .unwrap_err();

        assert_eq!(
            error,
            "field Second has an overlapping or misaligned offset 0x4"
        );
    }
}
