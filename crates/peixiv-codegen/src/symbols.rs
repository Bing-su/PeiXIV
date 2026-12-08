use std::collections::BTreeMap;
use std::io::Read;

use proc_macro2::TokenStream;
use quote::quote;
use serde::Deserialize;

use crate::module::{Module, option, table};

#[derive(Deserialize)]
pub(crate) struct SymbolCatalog {
    version: String,
    globals: BTreeMap<u64, String>,
    functions: BTreeMap<u64, String>,
    classes: BTreeMap<String, Option<Class>>,
}

#[derive(Deserialize)]
struct Class {
    #[serde(default)]
    vtbls: Vec<Vtable>,
    #[serde(default)]
    instances: Vec<Instance>,
    funcs: Option<BTreeMap<u64, String>>,
    #[serde(default)]
    vfuncs: BTreeMap<u64, String>,
}

#[derive(Deserialize)]
struct Vtable {
    ea: u64,
    base: Option<String>,
    size: Option<u64>,
}

#[derive(Deserialize)]
struct Instance {
    ea: u64,
    name: Option<String>,
    pointer: Option<bool>,
}

impl SymbolCatalog {
    pub(crate) fn from_yaml(reader: impl Read) -> Result<Self, serde_saphyr::Error> {
        serde_saphyr::from_reader(reader)
    }

    pub(crate) fn generate(&self) -> Module {
        let version = &self.version;
        let classes: Vec<_> = self
            .classes
            .iter()
            .map(|(name, details)| {
                let details = option(details.as_ref().map(Class::entry));
                quote! { super::super::Class { type_name: #name, details: #details } }
            })
            .collect();
        let mut module = Module::new(
            "symbols",
            quote! { pub },
            quote! {
                //! Symbol metadata supplied by the FFXIVClientStructs IDA export.
                //!
                //! Addresses are virtual addresses in the source export.
                /// Build recorded in the source export.
                pub const SOURCE_BUILD: &str = #version;

                #[derive(Debug)]
                pub struct Class {
                    pub type_name: &'static str,
                    /// An explicitly unannotated class has no details.
                    pub details: Option<ClassDetails>,
                }

                #[derive(Debug)]
                pub struct ClassDetails {
                    pub vtables: &'static [Vtable],
                    pub instances: &'static [Instance],
                    /// Member functions keyed by virtual address.
                    pub functions: &'static [(u64, &'static str)],
                    /// Virtual functions keyed by vtable slot.
                    pub virtual_functions: &'static [(u64, &'static str)],
                }

                #[derive(Debug)]
                pub struct Vtable {
                    pub address: u64,
                    pub base: Option<&'static str>,
                    pub size: Option<u64>,
                }

                #[derive(Debug)]
                pub struct Instance {
                    pub address: u64,
                    pub name: Option<&'static str>,
                    /// Whether the export explicitly marks this instance as a pointer.
                    pub pointer: Option<bool>,
                }

                pub use addresses::{FUNCTIONS, GLOBALS};
                pub use classes::CLASSES;

                #[must_use]
                pub fn get_class(type_name: &str) -> Option<&'static Class> {
                    CLASSES
                        .binary_search_by_key(&type_name, |class| class.type_name)
                        .ok()
                        .and_then(|index| CLASSES.get(index))
                }

                #[must_use]
                pub fn get_global(address: u64) -> Option<&'static str> {
                    find_address(GLOBALS, address)
                }

                #[must_use]
                pub fn get_function(address: u64) -> Option<&'static str> {
                    find_address(FUNCTIONS, address)
                }

                fn find_address(entries: &[(u64, &'static str)], address: u64) -> Option<&'static str> {
                    entries
                        .binary_search_by_key(&address, |(ea, _)| *ea)
                        .ok()
                        .and_then(|index| entries.get(index))
                        .map(|(_, name)| *name)
                }
            },
        );
        let globals = addresses(&self.globals);
        let functions = addresses(&self.functions);
        module.add_child(Module::new(
            "addresses",
            TokenStream::new(),
            quote! {
                pub static GLOBALS: &[(u64, &str)] = &[#(#globals),*];
                pub static FUNCTIONS: &[(u64, &str)] = &[#(#functions),*];
            },
        ));
        module.add_child(table("classes", "CLASSES", "Class", &classes));
        module
    }
}

impl Class {
    fn entry(&self) -> TokenStream {
        let vtables = self.vtbls.iter().map(|vtable| {
            let address = vtable.ea;
            let base = option(vtable.base.as_deref());
            let size = option(vtable.size);
            quote! { super::super::Vtable { address: #address, base: #base, size: #size } }
        });
        let instances = self.instances.iter().map(|instance| {
            let address = instance.ea;
            let name = option(instance.name.as_deref());
            let pointer = option(instance.pointer);
            quote! { super::super::Instance { address: #address, name: #name, pointer: #pointer } }
        });
        let functions = self.funcs.iter().flat_map(addresses);
        let virtual_functions = addresses(&self.vfuncs);
        quote! {
            super::super::ClassDetails {
                vtables: &[#(#vtables),*],
                instances: &[#(#instances),*],
                functions: &[#(#functions),*],
                virtual_functions: &[#(#virtual_functions),*],
            }
        }
    }
}

fn addresses(entries: &BTreeMap<u64, String>) -> impl Iterator<Item = TokenStream> {
    entries.iter().map(|(key, name)| quote! { (#key, #name) })
}
