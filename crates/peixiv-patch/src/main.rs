use std::path::PathBuf;
use std::process::ExitCode;

use tracing::error;
use usage_rs::Cli;

/// Apply the audited Korean FFXIV layouts and signatures to Dalamud.
#[derive(Cli)]
#[usage(bin = "peixiv-patch", version = env!("CARGO_PKG_VERSION"))]
struct Arguments {
    /// Directory containing Dalamud.dll and FFXIVClientStructs.dll.
    #[usage(long)]
    input_dir: PathBuf,
    /// New directory for the verified DLLs and manifest.json.
    #[usage(long)]
    output_dir: PathBuf,
}

fn main() -> ExitCode {
    let args = Arguments::parse();
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_target(false)
        .init();
    match peixiv_patch::patch(&args.input_dir, &args.output_dir) {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            error!(%error, "Dalamud patch failed");
            ExitCode::FAILURE
        }
    }
}
