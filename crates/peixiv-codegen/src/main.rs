mod catalog;
mod module;
mod native;
mod output;
mod symbols;

use std::error::Error;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};

use peixiv_codegen::layout::LayoutCatalog;
use proc_macro2::TokenStream;
use quote::quote;
use usage_rs::{Cli, ValueEnum};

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
    /// Target service region for the generated bindings.
    #[usage(long, value_enum, requires("version-file"))]
    region: Option<Region>,
    /// Path to ffxivgame.ver for the tagged client build.
    #[usage(long, requires("region"))]
    version_file: Option<PathBuf>,
    /// Write a Rust module tree to this directory.
    #[usage(long)]
    out_dir: Option<PathBuf>,
    /// Compare against an existing generated file or module directory.
    #[usage(long)]
    check: Option<PathBuf>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Region {
    Kr,
    Global,
}

impl Region {
    fn as_str(self) -> &'static str {
        match self {
            Self::Kr => "kr",
            Self::Global => "global",
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = Arguments::parse();
    let destination = match (args.out_dir.as_deref(), args.check.as_deref()) {
        (None, None) => Destination::Stdout,
        (Some(path), None) => Destination::Directory(path),
        (None, Some(path)) => Destination::Check(path),
        (Some(_), Some(_)) => return Err("--out-dir and --check cannot be used together".into()),
    };
    let metadata = match (args.region, args.version_file.as_deref()) {
        (Some(region), Some(path)) => client_build(region, path)?,
        (None, None) => TokenStream::new(),
        _ => return Err("--region and --version-file must be provided together".into()),
    };
    let input = File::open(&args.input)
        .map_err(|err| format!("could not open {}: {err}", args.input.display()))?;
    let catalog = LayoutCatalog::from_yaml(BufReader::new(input))?;
    let mut root = Module::new("generated", TokenStream::new(), metadata);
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

fn client_build(region: Region, path: &Path) -> Result<TokenStream, Box<dyn Error>> {
    let contents = fs::read_to_string(path)
        .map_err(|err| format!("could not read version file {}: {err}", path.display()))?;
    let build = contents.trim_ascii();
    if !valid_build(build) {
        return Err(format!(
            "invalid client build in {}: expected YYYY.MM.DD.NNNN.NNNN",
            path.display()
        )
        .into());
    }
    let region = region.as_str();

    Ok(quote! {
        /// Target service region supplied during generation.
        pub const CLIENT_REGION: &str = #region;
        /// Target game build read from ffxivgame.ver during generation.
        pub const CLIENT_BUILD: &str = #build;
    })
}

fn valid_build(build: &str) -> bool {
    let mut parts = build.split('.');
    [4, 2, 2, 4, 4].into_iter().all(|len| {
        parts
            .next()
            .is_some_and(|part| part.len() == len && part.bytes().all(|byte| byte.is_ascii_digit()))
    }) && parts.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::valid_build;

    #[test]
    fn checks_build_component_widths_and_digits() {
        assert!(valid_build("2026.11.25.0000.0000"));
        assert!(!valid_build("2026.1.25.0000.0000"));
        assert!(!valid_build("2026.11.25.0000.000x"));
        assert!(!valid_build("2026.11.25.0000.0000.0"));
    }
}
