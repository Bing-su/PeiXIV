//! Metadata from the FFXIVClientStructs CExporter.

use std::collections::BTreeMap;
use std::io::Read;

use serde::Deserialize;

pub mod korean;

/// Layouts and enumerations exported by FFXIVClientStructs.
#[derive(Debug, Deserialize)]
pub struct LayoutCatalog {
    #[serde(default)]
    enums: Vec<EnumLayout>,
    structs: Vec<StructLayout>,
}

impl LayoutCatalog {
    /// Reads a `ffxiv_structs.yml` export.
    ///
    /// # Errors
    ///
    /// Returns an error if the input cannot be read or decoded as a layout export.
    pub fn from_yaml(reader: impl Read) -> Result<Self, LayoutError> {
        // The complete upstream export exceeds the parser's default node budget.
        let budget = serde_saphyr::budget! {
            max_nodes: 1_000_000,
            max_events: 2_000_000,
        };
        let options = serde_saphyr::options! {
            budget: budget,
        };
        Ok(serde_saphyr::from_reader_with_options(reader, options)?)
    }

    #[must_use]
    pub fn structs(&self) -> &[StructLayout] {
        &self.structs
    }

    #[must_use]
    pub fn enums(&self) -> &[EnumLayout] {
        &self.enums
    }
}

/// An enum and its numeric constants.
#[derive(Debug, Deserialize)]
pub struct EnumLayout {
    pub r#type: String,
    pub name: String,
    pub namespace: String,
    pub underlying: String,
    pub flags: bool,
    /// Covers all signed and unsigned 64-bit enum constants.
    pub values: BTreeMap<String, i128>,
}

/// The declared layout of a single structure.
#[derive(Clone, Debug, Deserialize)]
pub struct StructLayout {
    pub r#type: String,
    pub name: String,
    pub namespace: Option<String>,
    #[serde(default)]
    pub r#union: bool,
    /// Size in bytes, when the exporter includes one.
    pub size: Option<u32>,
    pub fields: Vec<FieldLayout>,
    /// Vtable size as reported by the exporter.
    pub vtable_size: Option<u32>,
    /// An empty list denotes a vtable whose entries are unknown.
    /// An absent list denotes a type without virtual functions.
    pub virtual_functions: Option<Vec<VirtualFunctionLayout>>,
    #[serde(default)]
    pub member_functions: Vec<MemberFunctionLayout>,
    #[serde(default)]
    pub static_members: Vec<StaticMemberLayout>,
    #[serde(default)]
    pub static_member_functions: Vec<MemberFunctionLayout>,
}

/// A directly declared field and its position within the containing structure.
#[derive(Clone, Debug, Deserialize)]
pub struct FieldLayout {
    pub r#type: String,
    pub name: String,
    /// Byte offset from the start of the containing structure.
    pub offset: u32,
    /// Number of elements in a fixed array.
    pub size: Option<u32>,
    #[serde(default)]
    pub is_string: bool,
    #[serde(default)]
    pub base: bool,
    #[serde(default)]
    pub bits: Vec<BitFieldLayout>,
    pub return_type: Option<String>,
    pub parameters: Option<Vec<ParameterLayout>>,
}

/// A named range of bits within a field.
#[derive(Clone, Debug, Deserialize)]
pub struct BitFieldLayout {
    pub r#type: String,
    pub name: String,
    /// Bit offset relative to the containing field.
    pub offset: u32,
    /// Bit count as exported. Some upstream gap entries have a negative count.
    pub size: i32,
}

/// A parameter in a native function declaration.
#[derive(Clone, Debug, Deserialize)]
pub struct ParameterLayout {
    pub r#type: String,
    pub name: String,
}

/// A function at a known byte offset in a vtable.
#[derive(Clone, Debug, Deserialize)]
pub struct VirtualFunctionLayout {
    pub name: String,
    pub offset: u32,
    pub return_type: Option<String>,
    pub parameters: Option<Vec<ParameterLayout>>,
}

/// A member or static member function identified by a signature.
#[derive(Clone, Debug, Deserialize)]
pub struct MemberFunctionLayout {
    pub name: String,
    pub signature: String,
    pub return_type: String,
    pub parameters: Vec<ParameterLayout>,
}

/// A static member located using a signature.
#[derive(Clone, Debug, Deserialize)]
pub struct StaticMemberLayout {
    pub name: String,
    pub signature: String,
    pub relative_follow_offsets: Vec<u16>,
    pub is_pointer: bool,
    pub return_type: String,
}

/// Failure to read or deserialize a layout export.
#[derive(Debug, thiserror::Error)]
#[error("could not parse FFXIVClientStructs YAML: {0}")]
pub struct LayoutError(#[from] serde_saphyr::Error);
