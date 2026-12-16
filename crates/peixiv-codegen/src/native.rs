mod declaration;
mod korean;

pub(crate) use korean::bind_korean;

use std::collections::{BTreeMap, HashSet};

use heck::{ToSnakeCase, ToUpperCamelCase};
use peixiv_codegen::layout::{EnumLayout, StructLayout};
use proc_macro2::{Ident, Literal, TokenStream};
use quote::{format_ident, quote};
use sha2::{Digest, Sha256};

use crate::module::Module;

type NativeModules = BTreeMap<String, BTreeMap<Option<String>, TokenStream>>;
type NativeTypes<'a> = BTreeMap<&'a str, NativeType>;

struct NativeType {
    ident: Ident,
    size: u32,
    alignment: u32,
    fingerprint: [u8; 32],
}

pub(crate) struct Bindings<'a> {
    modules: NativeModules,
    types: NativeTypes<'a>,
    struct_names: BTreeMap<&'a str, String>,
}

impl Bindings<'_> {
    pub(crate) fn emitted_name(&self, name: &str) -> Option<String> {
        self.types.get(name).map(|ty| ty.ident.to_string())
    }

    pub(crate) fn into_module(self) -> Module {
        let fingerprints: String = self
            .types
            .iter()
            .map(|(name, ty)| {
                let name = Literal::byte_string(name.as_bytes());
                let fingerprint = Literal::byte_string(&ty.fingerprint);
                format!("        {name} => Some({fingerprint}),\n")
            })
            .collect();
        let abi = Module::from_source(
            "abi",
            quote! { pub(crate) },
            format!(
                r#"#[expect(clippy::too_many_lines, reason = "Generated lookup has one arm per native type")]
pub(crate) const fn fingerprint(name: &str) -> Option<&'static [u8; 32]> {{
    match name.as_bytes() {{
{fingerprints}        _ => None,
    }}
}}"#
            ),
        );
        let mut module = native_module(self.modules);
        module.add_child(abi);
        module
    }
}

pub(crate) fn bind<'a>(structs: &[&'a StructLayout], enums: &[&'a EnumLayout]) -> Bindings<'a> {
    let struct_names = native_names(structs.iter().map(|layout| (&layout.name, &layout.r#type)));
    // Preserve the established struct names when an enum wants the same name.
    let mut reserved: HashSet<_> = struct_names.iter().cloned().collect();
    let mut modules = NativeModules::new();
    let enum_types = bind_enums(enums, &mut reserved, &mut modules);
    let mut struct_types = BTreeMap::new();
    let mut emitted = HashSet::new();
    let struct_names: BTreeMap<_, _> = structs
        .iter()
        .map(|layout| layout.r#type.as_str())
        .zip(struct_names)
        .collect();
    for layout in structs {
        let namespace = Namespace::new(layout.namespace.as_deref());
        let Some(name) = struct_names.get(layout.r#type.as_str()) else {
            continue;
        };
        let Ok(ident) = syn::parse_str::<Ident>(name) else {
            continue;
        };
        let Some(size) = layout.size else {
            continue;
        };
        let Ok((tokens, alignment)) = declaration::structure(layout, &ident, |type_name| {
            let ty = enum_types.get(type_name)?;
            Some((namespace.type_path(&ty.ident), ty.size))
        }) else {
            continue;
        };
        if !emitted.insert(name) {
            continue;
        }
        let mut fingerprint = Sha256::new();
        fingerprint.update(tokens.to_string());
        for field in &layout.fields {
            let field_type = field.r#type.strip_suffix('*').unwrap_or(&field.r#type);
            if let Some(ty) = enum_types.get(field_type.trim_end()) {
                fingerprint.update(ty.fingerprint);
            }
        }
        struct_types.insert(
            layout.r#type.as_str(),
            NativeType {
                ident,
                size,
                alignment,
                fingerprint: fingerprint.finalize().into(),
            },
        );
        namespace.insert(&mut modules, tokens);
    }

    Bindings {
        modules,
        types: enum_types.into_iter().chain(struct_types).collect(),
        struct_names,
    }
}

fn native_names<'a>(layouts: impl Iterator<Item = (&'a String, &'a String)>) -> Vec<String> {
    let names: Vec<_> = layouts
        .map(|(name, full_name)| (name.to_upper_camel_case(), full_name))
        .collect();
    let mut counts = BTreeMap::new();
    for (name, _) in &names {
        *counts.entry(name.as_str()).or_insert(0) += 1;
    }
    names
        .iter()
        .map(|(name, full_name)| match counts.get(name.as_str()) {
            Some(1) => name.clone(),
            _ => full_name.to_upper_camel_case(),
        })
        .collect()
}

fn bind_enums<'a>(
    enums: &[&'a EnumLayout],
    reserved: &mut HashSet<String>,
    modules: &mut NativeModules,
) -> NativeTypes<'a> {
    let names = native_names(enums.iter().map(|layout| (&layout.name, &layout.r#type)));
    let mut types = BTreeMap::new();
    for (layout, name) in enums.iter().zip(names) {
        let Some(ident) = enum_name(&name, &layout.r#type, reserved) else {
            continue;
        };
        let Some((tokens, width)) = declaration::enumeration(layout, &ident) else {
            continue;
        };
        let fingerprint = Sha256::digest(tokens.to_string()).into();
        Namespace::new(Some(&layout.namespace)).insert(modules, tokens);
        reserved.insert(ident.to_string());
        types.insert(
            layout.r#type.as_str(),
            NativeType {
                ident,
                size: width,
                alignment: width,
                fingerprint,
            },
        );
    }
    types
}

fn enum_name(name: &str, full_name: &str, reserved: &HashSet<String>) -> Option<Ident> {
    let qualified = full_name.to_upper_camel_case();
    if let Some(ident) = [name, &qualified]
        .into_iter()
        .filter(|candidate| !reserved.contains(*candidate))
        .find_map(|candidate| syn::parse_str(candidate).ok())
    {
        return Some(ident);
    }
    let base = format!("Enum{qualified}");
    let mut ident: Ident = syn::parse_str(&base).ok()?;
    let mut suffix = 2;
    while reserved.contains(&ident.to_string()) {
        ident = format_ident!("{base}{suffix}");
        suffix += 1;
    }
    Some(ident)
}

fn native_module(native: NativeModules) -> Module {
    let reexports = native.keys().map(|name| reexport(name));
    let mut native_module = Module::new("native", quote! { pub }, quote! { #(#reexports)* })
        .with_attributes(quote! { #[cfg(target_pointer_width = "64")] });
    for (name, mut namespaces) in native {
        let mut items = namespaces.remove(&None).unwrap_or_default();
        items.extend(namespaces.keys().flatten().map(|name| reexport(name)));
        let mut group = Module::new(&name, TokenStream::new(), items);
        for (name, declarations) in namespaces {
            if let Some(name) = name {
                group.add_child(Module::new(&name, TokenStream::new(), declarations));
            }
        }
        native_module.add_child(group);
    }
    native_module
}

struct Namespace {
    group: String,
    submodule: Option<String>,
}

impl Namespace {
    fn new(namespace: Option<&str>) -> Self {
        let namespace = namespace.unwrap_or("unnamespaced");
        let (group, submodule) = namespace.split_once('.').unwrap_or((namespace, ""));
        let group = namespace_module(group);
        let submodule = (!submodule.is_empty())
            .then(|| namespace_module(submodule))
            .filter(|name| name != &group);
        Self { group, submodule }
    }

    fn type_path(&self, ident: &Ident) -> TokenStream {
        // Native types are re-exported at the root of the native module.
        if self.submodule.is_some() {
            quote! { super::super::#ident }
        } else {
            quote! { super::#ident }
        }
    }

    fn insert(self, modules: &mut NativeModules, tokens: TokenStream) {
        modules
            .entry(self.group)
            .or_default()
            .entry(self.submodule)
            .or_default()
            .extend(tokens);
    }
}

fn namespace_module(namespace: &str) -> String {
    let name = namespace.to_snake_case();
    if syn::parse_str::<Ident>(&name).is_ok() {
        name
    } else {
        format!("ns_{name}")
    }
}

fn reexport(module: &str) -> TokenStream {
    let module = format_ident!("{module}");
    quote! { pub use self::#module::*; }
}
