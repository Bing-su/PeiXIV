use std::{
    env,
    error::Error,
    fs,
    io::{self, Seek},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};

const UPSTREAM: &str = "https://kamori.goats.dev/Dalamud";
const DOTNET: &str = "https://builds.dotnet.microsoft.com/dotnet";
const BOOT_PATCH: &str = include_str!("dalamud-boot.patch");

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Release {
    assembly_version: String,
    runtime_version: String,
    download_url: String,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Assets {
    version: u32,
    package_url: String,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct BundleInputs {
    release: Release,
    assets: Assets,
    build_script_modified: SystemTime,
}

#[derive(Deserialize, Serialize)]
struct CachedBundle {
    inputs: BundleInputs,
    root: PathBuf,
}

pub fn prepare(out: &Path) -> Result<PathBuf, Box<dyn Error>> {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(180)))
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into();
    let version_url = format!("{UPSTREAM}/Release/VersionInfo?track=release");
    let release: Release =
        serde_json::from_reader(agent.get(&version_url).call()?.into_body().into_reader())?;
    let assets: Assets = serde_json::from_reader(
        agent
            .get(&format!("{UPSTREAM}/Asset/Meta"))
            .call()?
            .into_body()
            .into_reader(),
    )?;
    let inputs = BundleInputs {
        release,
        assets,
        build_script_modified: fs::metadata(env::current_exe()?)?.modified()?,
    };
    let index = out.join("release-bundle.json");
    if let Some(root) = cached_bundle(&index, &inputs) {
        println!("cargo::warning=PeiXIV release files: {}", root.display());
        return Ok(root);
    }

    let staged = tempfile::Builder::new().prefix("peixiv-").tempdir_in(out)?;
    prepare_files(staged.path(), &agent, &inputs)?;
    build_boot(
        out,
        &inputs.release.assembly_version,
        &staged.path().join("runtime"),
    )?;
    let cache = CachedBundle {
        inputs,
        root: staged.path().to_owned(),
    };
    let mut record = tempfile::NamedTempFile::new_in(out)?;
    serde_json::to_writer(record.as_file_mut(), &cache)?;
    record.persist(index)?;
    let root = staged.keep();
    println!("cargo::warning=PeiXIV release files: {}", root.display());
    Ok(root)
}

fn cached_bundle(index: &Path, inputs: &BundleInputs) -> Option<PathBuf> {
    let cache: CachedBundle = serde_json::from_slice(&fs::read(index).ok()?).ok()?;
    (cache.inputs == *inputs
        && [
            "runtime/patch.json",
            "runtime/Dalamud.dll",
            "runtime/cimgui.dll",
            "runtime/Dalamud.Boot.dll",
            "runtime/Dalamud.Injector.dll",
            "runtime/dotnet/dotnet.exe",
            "assets/asset.ver",
            "runtime/FFXIVClientStructs.dll",
        ]
        .iter()
        .all(|file| cache.root.join(file).is_file()))
    .then_some(cache.root)
}

fn prepare_files(
    root: &Path,
    agent: &ureq::Agent,
    inputs: &BundleInputs,
) -> Result<(), Box<dyn Error>> {
    let BundleInputs {
        release, assets, ..
    } = inputs;
    let runtime = root.join("runtime");
    unpack(agent, &release.download_url, &runtime)?;
    let patch = tempfile::tempdir_in(root)?;
    let output = patch.path().join("verified");
    let manifest = peixiv_patch::patch(&runtime, &output)?;
    if manifest.dalamud_version != release.assembly_version {
        return Err(
            "The downloaded Dalamud assembly does not match the stable release metadata".into(),
        );
    }
    let dll = runtime.join("FFXIVClientStructs.dll");
    fs::remove_file(&dll)?;
    fs::rename(output.join("FFXIVClientStructs.dll"), dll)?;
    fs::rename(output.join("manifest.json"), runtime.join("patch.json"))?;

    let version = &release.runtime_version;
    let dotnet = runtime.join("dotnet");
    for (product, archive) in [
        ("Runtime", "dotnet-runtime"),
        ("WindowsDesktop", "windowsdesktop-runtime"),
    ] {
        unpack(
            agent,
            &format!("{DOTNET}/{product}/{version}/{archive}-{version}-win-x64.zip"),
            &dotnet,
        )?;
    }
    let asset_dir = root.join("assets");
    unpack(agent, &assets.package_url, &asset_dir)?;
    fs::write(asset_dir.join("asset.ver"), assets.version.to_string())?;
    Ok(())
}

fn unpack(agent: &ureq::Agent, url: &str, destination: &Path) -> Result<(), Box<dyn Error>> {
    let mut file = tempfile::tempfile()?;
    let mut data = agent.get(url).call()?.into_body().into_reader();
    io::copy(&mut data, &mut file)?;
    file.rewind()?;
    zip::ZipArchive::new(file)?.extract(destination)?;
    Ok(())
}

fn build_boot(out: &Path, version: &str, runtime: &Path) -> Result<(), Box<dyn Error>> {
    let work = tempfile::tempdir_in(out)?;
    let source = work.path().join("source");
    run(Command::new("git")
        .args([
            "clone",
            "--config",
            "core.autocrlf=false",
            "--depth",
            "1",
            "--branch",
            version,
            "--recurse-submodules",
            "--shallow-submodules",
            "https://github.com/goatcorp/Dalamud.git",
        ])
        .arg(&source))?;
    let patch = work.path().join("dalamud-boot.patch");
    fs::write(&patch, BOOT_PATCH)?;
    run(Command::new("git")
        .current_dir(&source)
        .arg("apply")
        .arg(patch))?;
    run(Command::new("cmake")
        .current_dir(&source)
        .args(["--preset", "vs2026"]))?;
    run(Command::new("cmake").current_dir(&source).args([
        "--build",
        "build",
        "--config",
        "Release",
        "--target",
        "Dalamud.Boot",
    ]))?;
    fs::copy(
        source.join("bin/Release/Dalamud.Boot.dll"),
        runtime.join("Dalamud.Boot.dll"),
    )?;
    let pdb = runtime.join("Dalamud.Boot.pdb");
    let rebuilt_pdb = source.join("bin/Release/Dalamud.Boot.pdb");
    if rebuilt_pdb.is_file() {
        fs::copy(rebuilt_pdb, pdb)?;
    } else if pdb.is_file() {
        fs::remove_file(pdb)?;
    }
    Ok(())
}

fn run(command: &mut Command) -> Result<(), Box<dyn Error>> {
    let status = command.status()?;
    if !status.success() {
        return Err(format!("{command:?} exited with {status}").into());
    }
    Ok(())
}
