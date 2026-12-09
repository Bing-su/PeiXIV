mod catalog;
mod module;
mod native;
mod output;
mod symbols;

use std::error::Error;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::PathBuf;

use peixiv_codegen::layout::{LayoutCatalog, korean::KoreanLayouts};
use proc_macro2::TokenStream;
use usage_rs::{Cli, ValueEnum};

use crate::module::Module;
use crate::output::Destination;
use crate::symbols::SymbolCatalog;

#[derive(Clone, Copy, ValueEnum)]
enum Region {
    Global,
    Ko,
}

/// Generate Rust bindings from an FFXIVClientStructs YAML export.
///
/// Use --out-dir <directory> to generate bindings or --check <directory> to
/// verify existing bindings.
#[derive(Cli)]
#[usage(bin = "peixiv-codegen", version = env!("CARGO_PKG_VERSION"))]
struct Arguments {
    /// Path to the ffxiv_structs.yml export.
    #[usage(name = "ffxiv_structs.yml")]
    input: PathBuf,
    /// Client region. The Korean target applies the Korean layout profile.
    #[usage(long, value_enum, default = "global")]
    region: Region,
    /// Path to the IDA data.yml symbol export for the global target.
    #[usage(long)]
    symbols: Option<PathBuf>,
    /// Write a Rust module tree to this directory.
    #[usage(long)]
    out_dir: Option<PathBuf>,
    /// Compare against an existing generated module directory.
    #[usage(long)]
    check: Option<PathBuf>,
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = Arguments::parse();
    let destination = match (args.out_dir.as_deref(), args.check.as_deref()) {
        (None, None) => return Err("provide either --out-dir or --check".into()),
        (Some(path), None) => Destination::Directory(path),
        (None, Some(path)) => Destination::Check(path),
        (Some(_), Some(_)) => return Err("--out-dir and --check cannot be used together".into()),
    };
    let input = fs::read(&args.input)
        .map_err(|err| format!("could not open {}: {err}", args.input.display()))?;
    let root = match (args.region, args.symbols) {
        (Region::Global, Some(path)) => {
            let catalog = LayoutCatalog::from_yaml(input.as_slice())?;
            let input = File::open(&path)
                .map_err(|err| format!("could not open {}: {err}", path.display()))?;
            let symbols = SymbolCatalog::from_yaml(BufReader::new(input))
                .map_err(|err| format!("could not read symbol export {}: {err}", path.display()))?;
            let mut root = Module::new("generated", TokenStream::new(), TokenStream::new());
            for module in catalog::generate(&catalog) {
                root.add_child(module);
            }
            root.add_child(symbols.generate());
            root
        }
        (Region::Global, None) => return Err("provide --symbols for --region global".into()),
        (Region::Ko, Some(_)) => return Err("--symbols applies only to --region global".into()),
        (Region::Ko, None) => catalog::generate_korean(&KoreanLayouts::from_upstream(&input)?)?,
    };

    destination.emit(&root)
}
