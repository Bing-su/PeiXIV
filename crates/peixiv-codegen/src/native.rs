mod declaration;

use std::collections::{BTreeMap, HashSet};

use heck::{ToSnakeCase, ToUpperCamelCase};
use peixiv_codegen::layout::{EnumLayout, StructLayout};
use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};

use crate::module::Module;

type NativeModules = BTreeMap<String, BTreeMap<Option<String>, TokenStream>>;
type EnumTypes<'a> = BTreeMap<&'a str, (Ident, u32)>;

pub(crate) struct Bindings {
    pub(crate) module: Module,
    pub(crate) struct_names: Vec<Option<String>>,
    pub(crate) enum_names: Vec<Option<String>>,
}

pub(crate) fn bind(structs: &[&StructLayout], enums: &[&EnumLayout]) -> Bindings {
    let struct_names = native_names(structs.iter().map(|layout| (&layout.name, &layout.r#type)));
    // Preserve the established struct names when an enum wants the same name.
    let mut reserved: HashSet<_> = struct_names.iter().cloned().collect();
    let mut modules = NativeModules::new();
    let (enum_names, enum_types) = bind_enums(enums, &mut reserved, &mut modules);
    let mut emitted = HashSet::new();
    let struct_names = structs
        .iter()
        .zip(struct_names)
        .map(|(layout, name)| {
            let namespace = Namespace::new(layout.namespace.as_deref());
            let ident = syn::parse_str::<Ident>(&name).ok()?;
            let tokens = declaration::structure(layout, &ident, |type_name| {
                let (ident, width) = enum_types.get(type_name)?;
                let path = namespace.type_path(ident);
                Some((path, *width))
            })
            .ok()?;
            emitted.insert(name.clone()).then(|| {
                namespace.insert(&mut modules, tokens);
                name
            })
        })
        .collect();

    Bindings {
        module: native_module(modules),
        struct_names,
        enum_names,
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
) -> (Vec<Option<String>>, EnumTypes<'a>) {
    let names = native_names(enums.iter().map(|layout| (&layout.name, &layout.r#type)));
    let mut types = BTreeMap::new();
    let names = enums
        .iter()
        .zip(names)
        .map(|(layout, name)| {
            let ident = enum_name(&name, &layout.r#type, reserved)?;
            let (tokens, width) = declaration::enumeration(layout, &ident)?;
            Namespace::new(Some(&layout.namespace)).insert(modules, tokens);
            let name = ident.to_string();
            reserved.insert(name.clone());
            types.insert(layout.r#type.as_str(), (ident, width));
            Some(name)
        })
        .collect();
    (names, types)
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
