mod compatibility;
mod dalamud;
mod excel;
mod layouts;
mod signatures;

use std::{error::Error, fs, io::ErrorKind, path::Path};

use serde::Serialize;
use tracing::info;

use crate::compatibility::Compatibility;
pub use crate::compatibility::Release;
use crate::dalamud::{CLIENT_STRUCTS_DLL, DALAMUD_DLL, Distribution};
use crate::layouts::LayoutPatch;

#[derive(Serialize)]
pub struct PatchManifest {
    pub dalamud_version: String,
    pub korean_game_build: &'static str,
}

pub fn audited_release() -> Result<Release, Box<dyn Error>> {
    Ok(compatibility::load()?.release)
}

pub fn patch(input: &Path, output: &Path) -> Result<PatchManifest, Box<dyn Error>> {
    let profile = compatibility::load()?;
    let dalamud = dalamud::load(input, Some(&profile))?;
    excel::apply(&dalamud.core)?;
    signatures::apply(&dalamud, &profile)?;
    let patch = LayoutPatch::apply(&dalamud.client_structs)?;
    let manifest = PatchManifest {
        dalamud_version: dalamud.version.to_string(),
        korean_game_build: peixiv_client::ko::GAME_BUILD,
    };
    publish(&dalamud, &patch, &profile, &manifest, output)?;
    info!(
        fields = patch.fields_changed,
        inherited_fields = patch.inherited_fields_changed,
        sizes = patch.sizes_changed(),
        output = %output.display(),
        "Verified and wrote the patch bundle"
    );
    Ok(manifest)
}

fn publish(
    dalamud: &Distribution,
    patch: &LayoutPatch,
    profile: &Compatibility,
    manifest: &PatchManifest,
    output: &Path,
) -> Result<(), Box<dyn Error>> {
    let name = output
        .file_name()
        .ok_or("the output path must name a directory")?;
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let output = parent.join(name);
    fs::create_dir_all(parent)?;
    let staged = tempfile::tempdir_in(parent)?;
    dalamud
        .core
        .write_to_path(staged.path().join(DALAMUD_DLL))?;
    dalamud
        .client_structs
        .write_to_path(staged.path().join(CLIENT_STRUCTS_DLL))?;
    let written = dalamud::load(staged.path(), None)?;
    excel::verify(&written.core)?;
    signatures::verify(&written, profile)?;
    patch.verify(&written.client_structs)?;
    fs::write(
        staged.path().join("manifest.json"),
        serde_json::to_vec_pretty(manifest)?,
    )?;

    match fs::symlink_metadata(&output) {
        Ok(_) => return Err(format!("output path already exists: {}", output.display()).into()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    fs::rename(staged.path(), &output)
        .map_err(|error| format!("could not publish {}: {error}", output.display()).into())
}
