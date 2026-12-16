use std::error::Error;

use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize, PartialEq, Eq)]
pub struct Release {
    pub assembly_version: String,
    pub download_url: String,
}

#[derive(Deserialize)]
pub(crate) struct Compatibility {
    pub release: Release,
    pub game_build: String,
    pub game_sha256: String,
    pub dalamud_sha256: String,
    pub client_structs_version: String,
    pub client_structs_sha256: String,
    pub key_state: Vec<KeySignature>,
    pub client_structs: Vec<ClientSignature>,
}

#[derive(Deserialize)]
pub(crate) struct KeySignature {
    pub original: String,
    pub korean: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClientSignature {
    pub name: String,
    pub korean: String,
    pub relative_offset: Option<u16>,
}

impl Compatibility {
    fn validate_signatures(&self) -> Result<(), String> {
        for (index, signature) in self.key_state.iter().enumerate() {
            signature.validate(index)?;
        }
        for signature in &self.client_structs {
            signature.validate()?;
        }
        Ok(())
    }
}

impl KeySignature {
    fn validate(&self, index: usize) -> Result<(), String> {
        for (field, pattern) in [("original", &self.original), ("korean", &self.korean)] {
            signature_bytes(pattern).map_err(|error| {
                format!("invalid key_state[{index}].{field} in compatibility.json ({error})")
            })?;
        }
        Ok(())
    }
}

impl ClientSignature {
    fn validate(&self) -> Result<(), String> {
        let bytes = signature_bytes(&self.korean).map_err(|error| {
            format!(
                "invalid {} signature in compatibility.json ({error})",
                self.name
            )
        })?;
        // InteropGenerator groups candidates by the first byte before applying the mask.
        if bytes.first() == Some(&"??") {
            return Err(format!(
                "{} must start with a fixed byte in compatibility.json",
                self.name
            ));
        }
        if let Some(offset) = self.relative_offset {
            let start = usize::from(offset);
            if bytes.get(start..start + 4) != Some(&["??"; 4]) {
                return Err(format!(
                    "{} relative_offset {offset} must point to four wildcard bytes within the unpadded pattern in compatibility.json",
                    self.name
                ));
            }
        }
        Ok(())
    }
}

fn signature_bytes(pattern: &str) -> Result<Vec<&str>, &'static str> {
    let bytes: Vec<_> = pattern.split(' ').filter(|byte| !byte.is_empty()).collect();
    if bytes.iter().any(|&byte| {
        byte != "??" && (byte.len() != 2 || !byte.bytes().all(|digit| digit.is_ascii_hexdigit()))
    }) {
        return Err("expected space-separated hexadecimal byte pairs or ??");
    }
    if bytes.iter().all(|&byte| byte == "??") {
        return Err("expected at least one fixed byte");
    }
    Ok(bytes)
}

pub(crate) fn load() -> Result<Compatibility, Box<dyn Error>> {
    let profile: Compatibility = serde_json::from_str(include_str!("../compatibility.json"))?;
    if profile.game_build != peixiv_client::ko::GAME_BUILD
        || profile.game_sha256 != peixiv_client::ko::EXE_SHA256
    {
        return Err(format!(
            "compatibility.json targets game {} (SHA-256 {}), but the Korean bindings target {} (SHA-256 {}); verify the signatures before updating the profile",
            profile.game_build,
            profile.game_sha256,
            peixiv_client::ko::GAME_BUILD,
            peixiv_client::ko::EXE_SHA256
        )
        .into());
    }
    profile.validate_signatures()?;
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::{load, signature_bytes};

    #[test]
    fn rejects_malformed_key_state_signatures() {
        let mut profile = load().expect("load compatibility fixture");
        let key = profile
            .key_state
            .first_mut()
            .expect("missing KeyState fixture");
        key.korean = "invalid-signature".to_owned();
        assert!(matches!(
            profile.validate_signatures(),
            Err(error) if error.contains("key_state[0].korean")
        ));
        for pattern in [" ", "?? ??", "48\t8D"] {
            signature_bytes(pattern).expect_err("malformed signature should be rejected");
        }
    }

    #[test]
    fn rejects_offsets_outside_the_displacement() {
        let mut profile = load().expect("load compatibility fixture");
        // The packer would append two more wildcards to this six-byte pattern.
        for (pattern, offset) in [(None, 24), (Some("48 8D 05 ?? ?? ??"), 3)] {
            let font = profile
                .client_structs
                .iter_mut()
                .find(|signature| signature.name.ends_with(".GameFontTable"))
                .expect("missing GameFontTable fixture");
            if let Some(pattern) = pattern {
                font.korean = pattern.to_owned();
            }
            font.relative_offset = Some(offset);
            assert!(matches!(
                profile.validate_signatures(),
                Err(error) if error.contains(&format!("GameFontTable relative_offset {offset}"))
            ));
        }
    }
}
