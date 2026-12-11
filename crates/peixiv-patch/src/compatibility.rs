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
    Ok(profile)
}
