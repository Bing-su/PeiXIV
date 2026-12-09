mod dalamud;
mod layouts;

use std::error::Error;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use tracing::{error, info};
use usage_rs::Cli;

use crate::dalamud::CLIENT_STRUCTS_DLL;
use crate::layouts::LayoutPatch;

/// Apply the audited Korean FFXIV layouts to FFXIVClientStructs.dll.
#[derive(Cli)]
#[usage(bin = "peixiv-patch", version = env!("CARGO_PKG_VERSION"))]
struct Arguments {
    /// Directory containing Dalamud.dll and FFXIVClientStructs.dll.
    #[usage(long)]
    input_dir: PathBuf,
    /// New directory for the verified DLL and manifest.json.
    #[usage(long)]
    output_dir: PathBuf,
}

fn main() -> ExitCode {
    let args = Arguments::parse();
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_target(false)
        .init();
    match patch(&args.input_dir, &args.output_dir) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            error!(%error, "Dalamud patch failed");
            ExitCode::FAILURE
        }
    }
}

fn patch(input: &Path, output: &Path) -> Result<(), Box<dyn Error>> {
    let dalamud = dalamud::load(input)?;
    let patch = LayoutPatch::apply(&dalamud.client_structs)?;
    let manifest = serde_json::json!({
        "dalamud_version": dalamud.version.to_string(),
        "korean_game_build": peixiv_client::ko::GAME_BUILD,
    });
    let manifest = serde_json::to_vec_pretty(&manifest)?;
    publish(&dalamud.client_structs.write()?, &patch, &manifest, output)?;
    info!(
        fields = patch.fields_changed,
        inherited_fields = patch.inherited_fields_changed,
        sizes = patch.sizes_changed(),
        output = %output.display(),
        "Verified and wrote the patch bundle"
    );
    Ok(())
}

fn publish(
    bytes: &[u8],
    patch: &LayoutPatch,
    manifest: &[u8],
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
    fs::write(staged.path().join("manifest.json"), manifest)?;

    match fs::symlink_metadata(&output) {
        Ok(_) => return Err(format!("output path already exists: {}", output.display()).into()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    fs::rename(staged.path(), &output)
        .map_err(|error| format!("could not publish {}: {error}", output.display()).into())
}
