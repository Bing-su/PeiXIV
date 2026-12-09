#[cfg(windows)]
mod bundle;

#[cfg(windows)]
use std::path::PathBuf;
use std::{env, error::Error};

fn main() -> Result<(), Box<dyn Error>> {
    for path in ["build.rs", "bundle.rs", "dalamud-boot.patch"] {
        println!("cargo::rerun-if-changed={path}");
    }
    let windows_release = env::var("CARGO_CFG_TARGET_OS")? == "windows"
        && env::var("CARGO_CFG_TARGET_ARCH")? == "x86_64"
        && env::var("PROFILE")? == "release";
    if windows_release {
        #[cfg(windows)]
        {
            let out = env::var_os("OUT_DIR")
                .map(PathBuf::from)
                .ok_or("OUT_DIR is missing")?;
            // The release feed can change without any local Cargo input changing.
            println!(
                "cargo::rerun-if-changed={}",
                out.join("check-upstream-release").display()
            );
            let root = bundle::prepare(&out)?;
            println!("cargo::rustc-env=PEIXIV_BUNDLE_DIR={}", root.display());
        }
        #[cfg(not(windows))]
        return Err(
            "Building the PeiXIV release requires Windows and the upstream MSVC toolchain".into(),
        );
    }
    Ok(())
}
