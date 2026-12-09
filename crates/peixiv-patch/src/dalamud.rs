use std::error::Error;
use std::path::Path;

use hao::Module;
use hao::dotnet::entries::Version;

pub(crate) const CLIENT_STRUCTS_DLL: &str = "FFXIVClientStructs.dll";

pub(crate) struct Distribution {
    pub version: Version,
    pub client_structs: Module,
}

pub(crate) fn load(input_dir: &Path) -> Result<Distribution, Box<dyn Error>> {
    let dalamud = read_assembly(&input_dir.join("Dalamud.dll"))?;
    let client_structs = read_assembly(&input_dir.join(CLIENT_STRUCTS_DLL))?;
    let version = dalamud
        .assembly
        .as_ref()
        .filter(|entry| entry.get().name == "Dalamud")
        .map(|entry| entry.get().version)
        .ok_or("expected a Dalamud assembly manifest")?;

    verify_reference(&dalamud, &client_structs)?;
    Ok(Distribution {
        version,
        client_structs,
    })
}

pub(crate) fn read_assembly(path: &Path) -> Result<Module, Box<dyn Error>> {
    Module::from_path_no_resolve(path)
        .map_err(|error| format!("could not read {}: {error}", path.display()).into())
}

fn verify_reference(dalamud: &Module, module: &Module) -> Result<(), Box<dyn Error>> {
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

    Ok(())
}
