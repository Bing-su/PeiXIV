pub(crate) mod dotnet;
pub(crate) mod error;
#[cfg(any(test, all(windows, target_arch = "x86_64")))]
mod storage;

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use hao::Module;
use miette::{IntoDiagnostic, Result, WrapErr, bail, miette};
use serde::Deserialize;

use crate::{client::Client, file_result};

#[cfg_attr(
    not(any(test, all(windows, target_arch = "x86_64"))),
    expect(dead_code, reason = "only the Windows launcher connects to games")
)]
pub(crate) enum LaunchOutcome {
    Started,
    AlreadyLoaded { previous_logs: Option<PathBuf> },
}

const MANAGED_DLL: &str = "FFXIVClientStructs.dll";
const LOADER: &str = "Dalamud.Injector.dll";
const BOOT: &str = "Dalamud.Boot.dll";
const RUNTIME_CONFIG: &str = "Dalamud.runtimeconfig.json";
pub(crate) const PLUGINS: &str = "plugins";

pub(crate) fn profile_path(dir: &Path) -> PathBuf {
    dir.join("dalamud")
}

#[derive(Clone, Deserialize)]
struct PatchManifest {
    dalamud_version: String,
    korean_game_build: String,
}

#[derive(Clone)]
pub struct Bundle {
    pub(crate) requirements: dotnet::Requirements,
    #[cfg(all(windows, target_arch = "x86_64"))]
    root: PathBuf,
    patch: PatchManifest,
}

impl Bundle {
    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self {
            #[cfg(all(windows, target_arch = "x86_64"))]
            root: PathBuf::new(),
            patch: PatchManifest {
                dalamud_version: "test".into(),
                korean_game_build: "current".into(),
            },
            requirements: dotnet::Requirements::read(
                br#"{"runtimeOptions":{"rollForward":"LatestMinor","frameworks":[
                {"name":"Microsoft.NETCore.App","version":"10.0.0"},
                {"name":"Microsoft.WindowsDesktop.App","version":"10.0.0"}]}}"#,
            )
            .unwrap(),
        }
    }

    pub fn discover() -> Result<Self> {
        let root = resource_root().ok_or_else(|| {
            miette!("Dalamud 배포 파일을 찾을 수 없어요. 배포 번들을 사용해 주세요.")
        })?;
        Self::open(root)
    }

    fn open(root: PathBuf) -> Result<Self> {
        let runtime = root.join("runtime");
        if ![LOADER, BOOT, RUNTIME_CONFIG, "nethost.dll", "cimgui.dll"]
            .iter()
            .all(|name| runtime.join(name).is_file())
            || !root.join("assets/asset.ver").is_file()
        {
            bail!("Dalamud 배포 파일을 찾을 수 없어요. {}", root.display());
        }
        let manifest_path = runtime.join("patch.json");
        let requirements = dotnet::Requirements::read(&read(&runtime.join(RUNTIME_CONFIG))?)?;
        let patch: PatchManifest = serde_json::from_slice(&read(&manifest_path)?)
            .into_diagnostic()
            .wrap_err_with(|| {
                format!(
                    "한국판 패치 정보를 읽을 수 없어요. {}",
                    manifest_path.display()
                )
            })?;
        let dalamud = read_module(&read(&runtime.join("Dalamud.dll"))?, "Dalamud.dll")?;
        if assembly_version(&dalamud, "Dalamud")? != patch.dalamud_version {
            bail!("Dalamud.dll의 어셈블리 버전이 한국판 패치 정보와 달라요.");
        }
        let reference = dalamud
            .find_assembly_ref("FFXIVClientStructs")
            .ok_or_else(|| miette!("Dalamud.dll에서 {MANAGED_DLL} 참조를 찾을 수 없어요."))?;
        let patched_module = read_module(&read(&runtime.join(MANAGED_DLL))?, MANAGED_DLL)?;
        if reference.get().version.to_string()
            != assembly_version(&patched_module, "FFXIVClientStructs")?
        {
            bail!("패치 DLL과 Dalamud의 어셈블리 참조가 달라요. {MANAGED_DLL}");
        }
        tracing::debug!(version = %patch.dalamud_version, path = %root.display(), "Validated Dalamud bundle");
        Ok(Self {
            requirements,
            #[cfg(all(windows, target_arch = "x86_64"))]
            root,
            patch,
        })
    }

    pub fn version(&self) -> &str {
        &self.patch.dalamud_version
    }
    pub fn build(&self) -> &str {
        &self.patch.korean_game_build
    }
    pub fn start(
        &self,
        client: &Client,
        register_logs: impl FnOnce(&Path),
    ) -> Result<LaunchOutcome> {
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            windows::start(self, client, register_logs)
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            let _ = (client, register_logs);
            Err(miette!(
                "Windows x64의 실행 중인 게임에서 Dalamud를 불러올 수 있어요."
            ))
        }
    }
}

pub(crate) fn recent_logs() -> Result<Option<(crate::client::Process, PathBuf)>> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        windows::sessions()?.recent_logs()
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        Ok(None)
    }
}

fn resource_root() -> Option<PathBuf> {
    if let Ok(exe) = env::current_exe()
        && let Some(directory) = exe.parent()
        && directory.join("runtime").is_dir()
    {
        return Some(directory.to_owned());
    }
    option_env!("PEIXIV_BUNDLE_DIR").map(PathBuf::from)
}

fn read_module(bytes: &[u8], name: &str) -> Result<Module> {
    Module::from_bytes(bytes)
        .into_diagnostic()
        .wrap_err_with(|| format!("{name}의 어셈블리 메타데이터를 읽을 수 없어요."))
}

fn assembly_version(module: &Module, name: &str) -> Result<String> {
    let manifest = module
        .assembly
        .as_ref()
        .map(|entry| entry.get())
        .filter(|manifest| manifest.name == name)
        .ok_or_else(|| miette!("{name}의 어셈블리 메타데이터가 올바르지 않아요."))?;
    Ok(manifest.version.to_string())
}

fn read(path: &Path) -> Result<Vec<u8>> {
    file_result(path, fs::read(path))
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod windows;
