mod catalog;
mod module;
mod native;
mod output;
mod symbols;

use std::error::Error;
use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;

use peixiv_codegen::layout::LayoutCatalog;
use proc_macro2::TokenStream;
use usage_rs::Cli;

use crate::module::Module;
use crate::output::Destination;
use crate::symbols::SymbolCatalog;

/// Generate Rust bindings from an FFXIVClientStructs YAML export.
#[derive(Cli)]
#[usage(bin = "peixiv-codegen", version = env!("CARGO_PKG_VERSION"))]
struct Arguments {
    /// Path to the ffxiv_structs.yml export.
    #[usage(name = "ffxiv_structs.yml")]
    input: PathBuf,
    /// Path to the optional IDA data.yml symbol export.
    #[usage(long)]
    symbols: Option<PathBuf>,
    /// Write a Rust module tree to this directory.
    #[usage(long)]
    out_dir: Option<PathBuf>,
    /// Compare against an existing generated file or module directory.
    #[usage(long)]
    check: Option<PathBuf>,
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = Arguments::parse();
    let destination = match (args.out_dir.as_deref(), args.check.as_deref()) {
        (None, None) => Destination::Stdout,
        (Some(path), None) => Destination::Directory(path),
        (None, Some(path)) => Destination::Check(path),
        (Some(_), Some(_)) => return Err("--out-dir and --check cannot be used together".into()),
    };
    let input = File::open(&args.input)
        .map_err(|err| format!("could not open {}: {err}", args.input.display()))?;
    let catalog = LayoutCatalog::from_yaml(BufReader::new(input))?;
    let mut root = Module::new("generated", TokenStream::new(), TokenStream::new());
    for module in catalog::generate(&catalog) {
        root.add_child(module);
    }
    if let Some(path) = args.symbols {
        let input =
            File::open(&path).map_err(|err| format!("could not open {}: {err}", path.display()))?;
        let symbols = SymbolCatalog::from_yaml(BufReader::new(input))
            .map_err(|err| format!("could not read symbol export {}: {err}", path.display()))?;
        root.add_child(symbols.generate());
    }
    destination.emit(&root)
}
