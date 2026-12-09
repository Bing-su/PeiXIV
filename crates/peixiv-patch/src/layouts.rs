use std::collections::BTreeMap;

use hao::Module;
use hao::dotnet::entries::{Entry, Field, TypeDef, TypeDefOrRef};
use hao::dotnet::signature::TypeSig;
use peixiv_client::ko::layouts::OVERRIDES;
use peixiv_client::layouts::{FieldLayout, StructLayout, get_struct};
use thiserror::Error;

const ATK_MODULE: &str = "FFXIVClientStructs.FFXIV.Component.GUI.AtkModule";
const RAPTURE_ATK_MODULE: &str = "FFXIVClientStructs.FFXIV.Client.UI.RaptureAtkModule";

#[derive(Debug, Error)]
pub(crate) enum Error {
    #[error("missing {0}")]
    Missing(String),
    #[error("{member}: expected {expected:#x}, found {actual:#x}")]
    Unexpected {
        member: String,
        expected: u32,
        actual: u32,
    },
    #[error("{0} does not match the embedded base layout")]
    InheritedField(String),
}

#[derive(Default)]
pub(crate) struct LayoutPatch {
    checks: BTreeMap<String, TypeChecks>,
    pub fields_changed: usize,
    pub inherited_fields_changed: usize,
}

#[derive(Default)]
struct TypeChecks {
    size: Option<u32>,
    offsets: Vec<(String, u32)>,
}

impl LayoutPatch {
    pub(crate) fn apply(module: &Module) -> Result<Self, Error> {
        let mut patch = Self::default();
        for korean in OVERRIDES {
            let global = get_struct(korean.r#type)
                .ok_or_else(|| Error::Missing(format!("global layout for {}", korean.r#type)))?;
            let owner = format!(
                "FFXIVClientStructs.FFXIV.{}",
                korean.r#type.replace("::", ".")
            );
            let managed = find_type(module, &owner)?;

            if let Some(after) = korean.size
                && global.size != Some(after)
            {
                let before = global
                    .size
                    .ok_or_else(|| Error::Missing(format!("global size for {owner}")))?;
                patch.set_size(&owner, &managed, before, after)?;
            }

            let inherited = if owner == ATK_MODULE {
                Some(rapture_with_embedded_atk(module, &managed)?)
            } else {
                None
            };
            patch.set_offsets(&owner, &managed, global, korean, inherited.as_ref())?;
        }
        Ok(patch)
    }

    pub(crate) fn verify(&self, module: &Module) -> Result<(), Error> {
        for (owner, checks) in &self.checks {
            let ty = find_type(module, owner)?;
            let ty = ty.get();
            if let Some(size) = checks.size {
                expect_value(
                    &format!("{owner} size"),
                    ty.class_layout.map(|layout| layout.class_size),
                    size,
                )?;
            }
            for (name, offset) in &checks.offsets {
                let member = format!("{owner}.{name}");
                let field = ty
                    .find_field(name)
                    .ok_or_else(|| Error::Missing(member.clone()))?;
                expect_value(&member, field.get().offset, *offset)?;
            }
        }
        Ok(())
    }

    pub(crate) fn sizes_changed(&self) -> usize {
        self.checks
            .values()
            .filter(|checks| checks.size.is_some())
            .count()
    }

    fn set_size(
        &mut self,
        owner: &str,
        managed: &Entry<TypeDef>,
        before: u32,
        after: u32,
    ) -> Result<(), Error> {
        let member = format!("{owner} size");
        let mut ty = managed.get_mut();
        let layout = ty
            .class_layout
            .as_mut()
            .ok_or_else(|| Error::Missing(member.clone()))?;
        expect_value(&member, Some(layout.class_size), before)?;
        layout.class_size = after;
        self.checks.entry(owner.to_owned()).or_default().size = Some(after);
        Ok(())
    }

    fn set_offsets(
        &mut self,
        owner: &str,
        managed: &Entry<TypeDef>,
        global: &StructLayout,
        korean: &StructLayout,
        inherited: Option<&Entry<TypeDef>>,
    ) -> Result<(), Error> {
        for field in korean.fields {
            let original = global
                .fields
                .iter()
                .find(|item| item.name == field.name && item.base == field.base)
                .ok_or_else(|| {
                    Error::Missing(format!("global layout for {owner}.{}", field.name))
                })?;
            let entry = find_field(&managed.get(), field)
                .ok_or_else(|| Error::Missing(format!("{owner}.{}", field.name)))?;
            self.set_offset(owner, &entry, original.offset, field.offset)?;
            if original.offset == field.offset {
                continue;
            }

            self.fields_changed += 1;
            if owner == RAPTURE_ATK_MODULE && field.base && field.name == "ChangeEventInterface" {
                self.set_change_event_aliases(
                    managed,
                    &entry.get(),
                    original.offset,
                    field.offset,
                )?;
            }
            if let Some(rapture) = inherited
                && let Some(copy) = inherited_field(rapture, &entry.get())?
            {
                self.set_offset(RAPTURE_ATK_MODULE, &copy, original.offset, field.offset)?;
                self.inherited_fields_changed += 1;
            }
        }
        Ok(())
    }

    fn set_change_event_aliases(
        &mut self,
        rapture: &Entry<TypeDef>,
        embedded: &Field,
        before: u32,
        after: u32,
    ) -> Result<(), Error> {
        let TypeSig::ValueType(TypeDefOrRef::TypeDef(interface)) = &embedded.signature.ty else {
            return Err(Error::InheritedField(format!(
                "{RAPTURE_ATK_MODULE}.{}",
                embedded.name
            )));
        };
        let interface = interface.get();
        for name in ["NextInterface", "Owner"] {
            let member = format!("{RAPTURE_ATK_MODULE}.{name}");
            let nested = interface
                .find_field(name)
                .ok_or_else(|| Error::Missing(format!("{}.{name}", interface.full_name())))?;
            let nested = nested.get();
            let relative = nested.offset.ok_or_else(|| {
                Error::Missing(format!("offset for {}.{name}", interface.full_name()))
            })?;
            let copy =
                inherited_field(rapture, &nested)?.ok_or_else(|| Error::Missing(member.clone()))?;
            let (Some(old_offset), Some(new_offset)) =
                (before.checked_add(relative), after.checked_add(relative))
            else {
                return Err(Error::InheritedField(member));
            };
            self.set_offset(RAPTURE_ATK_MODULE, &copy, old_offset, new_offset)?;
            self.inherited_fields_changed += 1;
        }
        Ok(())
    }

    fn set_offset(
        &mut self,
        owner: &str,
        field: &Entry<Field>,
        before: u32,
        after: u32,
    ) -> Result<(), Error> {
        let mut field = field.get_mut();
        expect_value(&format!("{owner}.{}", field.name), field.offset, before)?;
        field.offset = Some(after);
        self.checks
            .entry(owner.to_owned())
            .or_default()
            .offsets
            .push((field.name.clone(), after));
        Ok(())
    }
}

fn find_type(module: &Module, name: &str) -> Result<Entry<TypeDef>, Error> {
    module
        .find_type_by_full_name(name)
        .ok_or_else(|| Error::Missing(name.to_owned()))
}

fn find_field(managed: &TypeDef, field: &FieldLayout) -> Option<Entry<Field>> {
    managed.find_field(field.name).or_else(|| {
        // ClientStructs exposes fixed arrays through properties backed by underscored fields.
        field.array_len?;
        let mut chars = field.name.chars();
        let first = chars.next()?.to_ascii_lowercase();
        managed.find_field(&format!("_{first}{}", chars.as_str()))
    })
}

fn rapture_with_embedded_atk(
    module: &Module,
    atk: &Entry<TypeDef>,
) -> Result<Entry<TypeDef>, Error> {
    let rapture = find_type(module, RAPTURE_ATK_MODULE)?;
    let embedded = rapture
        .get()
        .find_field("AtkModule")
        .ok_or_else(|| Error::Missing(format!("{RAPTURE_ATK_MODULE}.AtkModule")))?;
    let embedded = embedded.get();
    if embedded.offset != Some(0)
        || embedded.signature.ty != TypeSig::ValueType(TypeDefOrRef::TypeDef(atk.clone()))
    {
        return Err(Error::InheritedField(format!(
            "{RAPTURE_ATK_MODULE}.AtkModule"
        )));
    }
    Ok(rapture)
}

fn inherited_field(
    rapture: &Entry<TypeDef>,
    atk_field: &Field,
) -> Result<Option<Entry<Field>>, Error> {
    // Some public fields also have a flattened copy in RaptureAtkModule.
    let copy = rapture.get().find_field(&atk_field.name);
    if copy
        .as_ref()
        .is_some_and(|field| field.get().signature != atk_field.signature)
    {
        return Err(Error::InheritedField(format!(
            "{RAPTURE_ATK_MODULE}.{}",
            atk_field.name
        )));
    }
    Ok(copy)
}

fn expect_value(member: &str, actual: Option<u32>, expected: u32) -> Result<(), Error> {
    match actual {
        Some(actual) if actual == expected => Ok(()),
        Some(actual) => Err(Error::Unexpected {
            member: member.to_owned(),
            expected,
            actual,
        }),
        None => Err(Error::Missing(member.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use hao::prelude::{FieldSig, ModuleKind, PrimitiveType, TargetRuntime, TypeAttributes};

    use super::*;

    #[test]
    fn moves_change_event_interface_aliases_in_output_dll() {
        let mut module = Module::new("Fixture", ModuleKind::Dll, TargetRuntime::NetCore(9));
        let interface = module.add_type(TypeDef::new(
            TypeAttributes::Public | TypeAttributes::ExplicitLayout,
            "Fixture",
            "ChangeEventInterface",
            None,
        ));
        let rapture = module.add_type(TypeDef::new(
            TypeAttributes::Public | TypeAttributes::ExplicitLayout,
            "FFXIVClientStructs.FFXIV.Client.UI",
            "RaptureAtkModule",
            None,
        ));
        for (name, offset) in [("NextInterface", 0x8), ("Owner", 0x10)] {
            let field = Field {
                name: name.to_owned(),
                signature: FieldSig {
                    ty: TypeSig::Primitive(PrimitiveType::U8),
                },
                offset: Some(offset),
                ..Field::default()
            };
            interface.add_field(field.clone());
            rapture.add_field(Field {
                offset: Some(0x82f0 + offset),
                ..field
            });
        }
        let embedded = Field {
            name: "ChangeEventInterface".to_owned(),
            signature: FieldSig {
                ty: TypeSig::ValueType(TypeDefOrRef::TypeDef(interface)),
            },
            offset: Some(0x82f0),
            ..Field::default()
        };
        let mut patch = LayoutPatch::default();
        patch
            .set_change_event_aliases(&rapture, &embedded, 0x82f0, 0x82e0)
            .expect("move inherited fields");
        let bytes = module.write().expect("serialize patched module");
        let output = Module::from_bytes(&bytes).expect("reopen patched module");
        patch
            .verify(&output)
            .expect("verify recorded field offsets");
        let rapture = output
            .find_type_by_full_name(RAPTURE_ATK_MODULE)
            .expect("find RaptureAtkModule");
        for (name, offset) in [("NextInterface", 0x82e8), ("Owner", 0x82f0)] {
            let field = rapture
                .get()
                .find_field(name)
                .expect("find inherited field");
            assert_eq!(field.get().offset, Some(offset));
        }
    }
}
