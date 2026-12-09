//! Verified layout differences for the Korean client.

use std::collections::BTreeMap;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{LayoutCatalog, LayoutError, StructLayout};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    build: String,
    exe_sha256: String,
    upstream_revision: String,
    upstream_layout_sha256: String,
    structs: BTreeMap<String, StructPatch>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StructPatch {
    size: [u32; 2],
    #[serde(default)]
    fields: BTreeMap<String, [u32; 2]>,
}

/// Upstream layouts with verified Korean sizes and offsets applied.
pub struct KoreanLayouts {
    pub build: String,
    pub exe_sha256: String,
    pub upstream_revision: String,
    pub structs: Vec<StructLayout>,
    /// The audited upstream catalog used to resolve shared native types.
    pub upstream: LayoutCatalog,
}

impl KoreanLayouts {
    /// Applies the Korean profile to the affected upstream structures.
    ///
    /// # Errors
    ///
    /// Returns an error when the input differs from the audited export or
    /// the profile disagrees with its recorded sizes or offsets.
    pub fn from_upstream(input: &[u8]) -> Result<Self, ProfileError> {
        let profile = serde_saphyr::from_str(include_str!("../../profiles/ko.yml"))?;
        Self::from_audited_export(input, profile)
    }

    fn from_audited_export(input: &[u8], profile: Profile) -> Result<Self, ProfileError> {
        if layout_hash(input) != profile.upstream_layout_sha256 {
            return Err(ProfileError::Mismatch(format!(
                "expected the audited layout export from {} (SHA-256 {})",
                profile.upstream_revision, profile.upstream_layout_sha256
            )));
        }
        Self::apply(LayoutCatalog::from_yaml(input)?, profile)
    }

    fn apply(catalog: LayoutCatalog, profile: Profile) -> Result<Self, ProfileError> {
        let mut structs = Vec::with_capacity(profile.structs.len());
        for (name, patch) in profile.structs {
            let mut matching = catalog
                .structs
                .iter()
                .filter(|layout| layout.r#type == name);
            let Some(layout) = matching.next() else {
                return Err(ProfileError::Mismatch(format!("missing type {name}")));
            };
            if matching.next().is_some() {
                return Err(ProfileError::Mismatch(format!("duplicate type {name}")));
            }
            structs.push(patch.apply(layout.clone())?);
        }
        Ok(Self {
            build: profile.build,
            exe_sha256: profile.exe_sha256,
            upstream_revision: profile.upstream_revision,
            structs,
            upstream: catalog,
        })
    }
}

fn layout_hash(input: &[u8]) -> String {
    Sha256::digest(input)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl StructPatch {
    fn apply(self, mut layout: StructLayout) -> Result<StructLayout, ProfileError> {
        let name = &layout.r#type;
        let [expected_size, ko_size] = self.size;
        if layout.size != Some(expected_size) {
            return Err(ProfileError::Mismatch(format!(
                "{name} expected upstream size {expected_size:#x}, found {:?}",
                layout.size
            )));
        }
        for (name_in_struct, &[expected, offset]) in &self.fields {
            let mut matching = layout
                .fields
                .iter_mut()
                .filter(|field| &field.name == name_in_struct);
            let Some(field) = matching.next() else {
                return Err(ProfileError::Mismatch(format!(
                    "missing field {name}.{name_in_struct}"
                )));
            };
            if matching.next().is_some() {
                return Err(ProfileError::Mismatch(format!(
                    "duplicate field {name}.{name_in_struct}"
                )));
            }
            if field.offset != expected {
                return Err(ProfileError::Mismatch(format!(
                    "{name}.{name_in_struct} expected upstream offset {expected:#x}, found {:#x}",
                    field.offset
                )));
            }
            if offset >= ko_size {
                return Err(ProfileError::Mismatch(format!(
                    "{name}.{name_in_struct} offset {offset:#x} is outside Korean size {ko_size:#x}"
                )));
            }
            field.offset = offset;
        }
        layout
            .fields
            .retain(|field| self.fields.contains_key(&field.name));
        layout.size = Some(ko_size);
        Ok(layout)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("could not parse Korean layout profile: {0}")]
    Parse(#[from] serde_saphyr::Error),
    #[error(transparent)]
    Layout(#[from] LayoutError),
    #[error("Korean layout profile mismatch: {0}")]
    Mismatch(String),
}

#[cfg(test)]
mod tests {
    use super::{KoreanLayouts, LayoutCatalog, Profile, ProfileError, layout_hash};

    const UPSTREAM: &str = "
structs:
  - type: Example
    name: Example
    size: 16
    fields:
      - { type: int, name: Count, offset: 4 }
      - { type: int, name: Other, offset: 8 }
";

    const PROFILE: &str = "
build: test
exe_sha256: test
upstream_revision: test
upstream_layout_sha256: test
structs:
  Example:
    size: [16, 12]
    fields:
      Count: [4, 0]
";

    #[test]
    fn publishes_only_verified_fields() {
        let catalog = LayoutCatalog::from_yaml(UPSTREAM.as_bytes()).expect("valid fixture");
        let profile: Profile = serde_saphyr::from_str(PROFILE).expect("valid profile");
        let korean = KoreanLayouts::apply(catalog, profile).expect("profile matches");
        let layout = korean.structs.first().expect("Korean layout");

        assert_eq!(layout.size, Some(12));
        assert_eq!(
            layout
                .fields
                .iter()
                .map(|field| (field.name.as_str(), field.offset))
                .collect::<Vec<_>>(),
            vec![("Count", 0)]
        );
    }

    #[test]
    fn rejects_field_shape_changes_at_the_same_offset() {
        let mut profile: Profile = serde_saphyr::from_str(PROFILE).expect("valid profile");
        profile.upstream_layout_sha256 = layout_hash(UPSTREAM.as_bytes());
        let changed = UPSTREAM.replace("name: Count, offset: 4", "name: Count, offset: 4, size: 2");
        assert!(matches!(
            KoreanLayouts::from_audited_export(changed.as_bytes(), profile),
            Err(ProfileError::Mismatch(message)) if message.contains("audited layout export")
        ));
    }

    #[test]
    fn rejects_an_upstream_offset_that_disagrees_with_evidence() {
        let changed = UPSTREAM.replace("name: Count, offset: 4", "name: Count, offset: 12");
        let catalog = LayoutCatalog::from_yaml(changed.as_bytes()).expect("valid fixture");
        let profile: Profile = serde_saphyr::from_str(PROFILE).expect("valid profile");

        assert!(matches!(
            KoreanLayouts::apply(catalog, profile),
            Err(ProfileError::Mismatch(message))
                if message == "Example.Count expected upstream offset 0x4, found 0xc"
        ));
    }
}
