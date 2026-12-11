use std::path::Path;
use std::{error::Error, fs};

use hao::Module;
use hao::dotnet::entries::Version;
use sha2::{Digest, Sha256};

use crate::compatibility::Compatibility;

pub(crate) const DALAMUD_DLL: &str = "Dalamud.dll";
pub(crate) const CLIENT_STRUCTS_DLL: &str = "FFXIVClientStructs.dll";

pub(crate) struct Distribution {
    pub version: Version,
    pub core: Module,
    pub client_structs: Module,
}

pub(crate) fn load(
    input_dir: &Path,
    original: Option<&Compatibility>,
) -> Result<Distribution, Box<dyn Error>> {
    let dalamud = read_assembly(
        &input_dir.join(DALAMUD_DLL),
        original.map(|profile| profile.dalamud_sha256.as_str()),
    )?;
    let client_structs = read_assembly(
        &input_dir.join(CLIENT_STRUCTS_DLL),
        original.map(|profile| profile.client_structs_sha256.as_str()),
    )?;
    let version = dalamud
        .assembly
        .as_ref()
        .filter(|entry| entry.get().name == "Dalamud")
        .map(|entry| entry.get().version)
        .ok_or("expected a Dalamud assembly manifest")?;

    let client_version = verify_reference(&dalamud, &client_structs)?;
    if let Some(profile) = original
        && (version.to_string() != profile.release.assembly_version
            || client_version.to_string() != profile.client_structs_version)
    {
        return Err(format!(
            "compatibility.json specifies Dalamud {} and FFXIVClientStructs {}, but the audited DLLs report {version} and {client_version}",
            profile.release.assembly_version, profile.client_structs_version
        )
        .into());
    }
    Ok(Distribution {
        version,
        core: dalamud,
        client_structs,
    })
}

fn read_assembly(path: &Path, expected_sha256: Option<&str>) -> Result<Module, Box<dyn Error>> {
    let bytes =
        fs::read(path).map_err(|error| format!("could not read {}: {error}", path.display()))?;
    if let Some(expected) = expected_sha256 {
        let actual: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if actual != expected {
            return Err(format!(
                "{} does not match the audited DLL (SHA-256 {actual}, expected {expected})",
                path.display()
            )
            .into());
        }
    }
    Module::from_bytes(&bytes)
        .map_err(|error| format!("could not read {}: {error}", path.display()).into())
}

fn verify_reference(dalamud: &Module, module: &Module) -> Result<Version, Box<dyn Error>> {
    let reference = dalamud
        .find_assembly_ref("FFXIVClientStructs")
        .ok_or("Dalamud.dll does not reference FFXIVClientStructs")?;
    let assembly = module
        .assembly
        .as_ref()
        .ok_or("FFXIVClientStructs.dll has no assembly manifest")?;
    let reference = reference.get();
    let assembly = assembly.get();
    if assembly.name != reference.name || assembly.version != reference.version {
        return Err(format!(
            "Dalamud.dll references {} {}, but the supplied assembly is {} {}",
            reference.name, reference.version, assembly.name, assembly.version
        )
        .into());
    }

    Ok(assembly.version)
}
