use peixiv_codegen::layout::{EnumLayout, FieldLayout, LayoutCatalog, StructLayout};
use proc_macro2::TokenStream;
use quote::quote;

use crate::module::{Module, option, table};
use crate::native::{Bindings, bind};

pub(crate) fn generate(catalog: &LayoutCatalog) -> [Module; 2] {
    let mut structs: Vec<_> = catalog.structs().iter().collect();
    structs.sort_by_key(|layout| &layout.r#type);
    let mut enums: Vec<_> = catalog.enums().iter().collect();
    enums.sort_by_key(|layout| &layout.r#type);

    let Bindings {
        module,
        struct_names,
        enum_names,
    } = bind(&structs, &enums);
    let struct_entries: Vec<_> = structs
        .into_iter()
        .zip(struct_names)
        .map(|(layout, name)| struct_entry(layout, name.as_deref()))
        .collect();
    let enum_entries: Vec<_> = enums
        .into_iter()
        .zip(enum_names)
        .map(|(layout, name)| enum_entry(layout, name.as_deref()))
        .collect();

    [module, layout_module(&struct_entries, &enum_entries)]
}

fn layout_module(entries: &[TokenStream], enum_entries: &[TokenStream]) -> Module {
    let mut layouts = Module::new(
        "layouts",
        quote! { pub },
        quote! {
                #[derive(Debug)]
                pub struct StructLayout {
                    pub type_name: &'static str,
                    pub name: &'static str,
                    pub namespace: Option<&'static str>,
                    pub size: Option<u32>,
                    pub is_union: bool,
                    pub vtable_size: Option<u32>,
                    pub has_vtable: bool,
                    pub fields: &'static [FieldLayout],
                    /// Name in the native module when this layout can be represented.
                    pub native_type: Option<&'static str>,
                }

                #[derive(Debug)]
                pub struct FieldLayout {
                    pub name: &'static str,
                    pub type_name: &'static str,
                    pub offset: u32,
                    pub array_len: Option<u32>,
                    pub is_string: bool,
                    pub base: bool,
                    pub bits: &'static [BitFieldLayout],
                }

                #[derive(Debug)]
                pub struct BitFieldLayout {
                    pub name: &'static str,
                    pub type_name: &'static str,
                    pub offset: u32,
                    pub size: i32,
                }

                #[derive(Debug)]
                pub struct EnumLayout {
                    pub type_name: &'static str,
                    pub name: &'static str,
                    pub namespace: &'static str,
                    pub underlying: &'static str,
                    pub flags: bool,
                    pub values: &'static [(&'static str, i128)],
                    /// Name in the native module when this enum can be represented.
                    pub native_type: Option<&'static str>,
                }

                pub use enums::ENUMS;
                pub use structs::STRUCTS;

                #[must_use]
                pub fn get_struct(type_name: &str) -> Option<&'static StructLayout> {
                    STRUCTS
                        .binary_search_by_key(&type_name, |layout| layout.type_name)
                        .ok()
                        .and_then(|index| STRUCTS.get(index))
                }

                #[must_use]
                pub fn get_enum(type_name: &str) -> Option<&'static EnumLayout> {
                    ENUMS
                        .binary_search_by_key(&type_name, |layout| layout.type_name)
                        .ok()
                        .and_then(|index| ENUMS.get(index))
                }
        },
    );
    layouts.add_child(table("structs", "STRUCTS", "StructLayout", entries));
    layouts.add_child(table("enums", "ENUMS", "EnumLayout", enum_entries));
    layouts
}

fn struct_entry(layout: &StructLayout, native_name: Option<&str>) -> TokenStream {
    let type_name = &layout.r#type;
    let name = &layout.name;
    let namespace = option(layout.namespace.as_deref());
    let size = option(layout.size);
    let is_union = layout.r#union;
    let vtable_size = option(layout.vtable_size);
    let has_vtable = layout.vtable_size.is_some() || layout.virtual_functions.is_some();
    let native_type = option(native_name);
    let fields = layout.fields.iter().map(field_entry);
    quote! {
        super::super::StructLayout {
            type_name: #type_name, name: #name, namespace: #namespace, size: #size,
            is_union: #is_union, vtable_size: #vtable_size, has_vtable: #has_vtable,
            fields: &[#(#fields)*], native_type: #native_type,
        }
    }
}

fn field_entry(field: &FieldLayout) -> TokenStream {
    let name = &field.name;
    let type_name = &field.r#type;
    let offset = field.offset;
    let array_len = option(field.size);
    let is_string = field.is_string;
    let base = field.base;
    let bits = field.bits.iter().map(|bit| {
        let name = &bit.name;
        let type_name = &bit.r#type;
        let offset = bit.offset;
        let size = bit.size;
        quote! { super::super::BitFieldLayout { name: #name, type_name: #type_name, offset: #offset, size: #size }, }
    });
    quote! {
        super::super::FieldLayout {
            name: #name, type_name: #type_name, offset: #offset, array_len: #array_len,
            is_string: #is_string, base: #base, bits: &[#(#bits)*],
        },
    }
}

fn enum_entry(layout: &EnumLayout, native_name: Option<&str>) -> TokenStream {
    let type_name = &layout.r#type;
    let name = &layout.name;
    let namespace = &layout.namespace;
    let underlying = &layout.underlying;
    let flags = layout.flags;
    let native_type = option(native_name);
    let values = layout
        .values
        .iter()
        .map(|(name, value)| quote! { (#name, #value), });
    quote! {
        super::super::EnumLayout {
            type_name: #type_name, name: #name, namespace: #namespace,
            underlying: #underlying, flags: #flags, values: &[#(#values)*], native_type: #native_type,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use peixiv_codegen::layout::LayoutCatalog;

    use super::generate;

    #[test]
    fn connects_enum_wrappers_to_native_fields_and_retains_unsupported_metadata()
    -> Result<(), Box<dyn std::error::Error>> {
        let yaml = r"
enums:
- {type: Example::Flags, name: Flags, namespace: Example, underlying: 'unsigned __int64', flags: true, values: {All: 18446744073709551615}}
- {type: Example::TooWide, name: TooWide, namespace: Example, underlying: byte, flags: false, values: {Overflow: 256}}
structs:
- type: Example::Nested::Entry
  name: Entry
  namespace: Example.Nested
  size: 24
  fields:
  - {type: 'Example::Flags', name: Type, offset: 0, size: 2}
  - {type: 'Example::Flags*', name: Flags, offset: 16}
";
        let catalog = LayoutCatalog::from_yaml(yaml.as_bytes())?;
        let directory = tempfile::tempdir()?;
        let [native, layouts] = generate(&catalog);
        native.write_to(&directory.path().join("native"))?;
        layouts.write_to(&directory.path().join("layouts"))?;
        let wrappers = fs::read_to_string(directory.path().join("native/example/mod.rs"))?;
        let native_fields = fs::read_to_string(directory.path().join("native/example/nested.rs"))?;
        let enum_layouts = fs::read_to_string(directory.path().join("layouts/enums/part_000.rs"))?;

        assert!(wrappers.contains("repr (transparent)"));
        assert!(wrappers.contains("pub struct Flags (pub u64)"));
        assert!(wrappers.contains("ALL : Self = Self (18446744073709551615)"));
        assert!(native_fields.contains("pub r#type : [super :: super :: Flags ; 2usize]"));
        assert!(native_fields.contains("pub flags : * mut super :: super :: Flags"));
        assert!(!wrappers.contains("pub struct TooWide"));
        assert!(enum_layouts.contains("Example::TooWide"));
        assert!(enum_layouts.contains("native_type : Some (\"Flags\")"));
        assert!(enum_layouts.contains("native_type : None"));
        Ok(())
    }

    #[test]
    fn includes_metadata_when_native_layout_is_unavailable()
    -> Result<(), Box<dyn std::error::Error>> {
        let yaml = r"
enums:
- {type: Example::State, name: State, namespace: Example, underlying: int, flags: false, values: {A: 1}}
structs:
- type: Example::Zed
  name: Zed
  virtual_functions: []
  fields:
  - {type: int, name: Value, offset: 8}
- type: Example::Alpha
  name: Alpha
  size: 4
  fields:
  - {type: int, name: Value, offset: 0}
";
        let catalog = LayoutCatalog::from_yaml(yaml.as_bytes())?;
        let directory = tempfile::tempdir()?;
        let [native, layouts] = generate(&catalog);
        native.write_to(&directory.path().join("native"))?;
        layouts.write_to(&directory.path().join("layouts"))?;
        let native = fs::read_to_string(directory.path().join("native/unnamespaced.rs"))?;
        let structs = fs::read_to_string(directory.path().join("layouts/structs/part_000.rs"))?;
        let enums = fs::read_to_string(directory.path().join("layouts/enums/part_000.rs"))?;

        assert!(native.contains("pub struct Alpha"));
        assert!(!native.contains("pub struct Zed"));
        let alpha = structs
            .find("Example::Alpha")
            .ok_or("missing layout for Alpha")?;
        let zed = structs
            .find("Example::Zed")
            .ok_or("missing layout for Zed")?;
        assert!(alpha < zed);
        assert!(enums.contains("Example::State"));
        assert!(structs.contains("offset : 8u32"));
        assert!(structs.contains("has_vtable : true"));
        assert!(structs.contains("native_type : None"));
        Ok(())
    }
}
