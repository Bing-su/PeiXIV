mod dalamud;
mod layouts;

use std::{error::Error, fs, io::ErrorKind, path::Path};

use serde::Serialize;
use tracing::info;

use crate::dalamud::CLIENT_STRUCTS_DLL;
use crate::layouts::LayoutPatch;

#[derive(Serialize)]
pub struct PatchManifest {
    pub dalamud_version: String,
    pub korean_game_build: &'static str,
}

pub fn patch(input: &Path, output: &Path) -> Result<PatchManifest, Box<dyn Error>> {
    let dalamud = dalamud::load(input)?;
    let patch = LayoutPatch::apply(&dalamud.client_structs)?;
    let manifest = PatchManifest {
        dalamud_version: dalamud.version.to_string(),
        korean_game_build: peixiv_client::ko::GAME_BUILD,
    };
    publish(&dalamud.client_structs.write()?, &patch, &manifest, output)?;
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
    bytes: &[u8],
    patch: &LayoutPatch,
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
    let dll = staged.path().join(CLIENT_STRUCTS_DLL);
    fs::write(&dll, bytes)?;
    patch.verify(&dalamud::read_assembly(&dll)?)?;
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
