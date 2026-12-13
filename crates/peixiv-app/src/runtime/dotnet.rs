use miette::{IntoDiagnostic, Result, WrapErr, bail};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const DESKTOP: &str = "Microsoft.WindowsDesktop.App";
const CORE: &str = "Microsoft.NETCore.App";

#[cfg(any(test, all(windows, target_arch = "x86_64")))]
pub(super) fn host_in(root: &std::path::Path) -> Result<Option<PathBuf>> {
    if !root.is_absolute() {
        bail!("등록된 .NET 경로가 올바르지 않아요. {}", root.display());
    }
    let exe = root.join("dotnet.exe");
    match std::fs::metadata(&exe) {
        Ok(metadata) if metadata.is_file() => Ok(Some(exe)),
        Ok(_) => {
            bail!("등록된 .NET 경로가 파일이 아니에요. {}", exe.display());
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error)
            .into_diagnostic()
            .wrap_err("등록된 .NET 실행 파일을 확인할 수 없어요."),
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Framework {
    name: String,
    version: Version,
    #[serde(rename = "rollForward", skip_serializing_if = "Option::is_none")]
    roll_forward: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Requirements {
    frameworks: Vec<Framework>,
    roll_forward: Option<String>,
}

impl Requirements {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Config {
            #[serde(rename = "runtimeOptions")]
            options: Options,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Options {
            #[serde(default)]
            frameworks: Vec<Framework>,
            framework: Option<Framework>,
            roll_forward: Option<String>,
        }
        let mut options = serde_json::from_slice::<Config>(bytes)
            .into_diagnostic()
            .wrap_err("Dalamud의 .NET 실행 요구 사항을 읽을 수 없어요.")?
            .options;
        options.frameworks.extend(options.framework);
        if options.frameworks.is_empty() {
            bail!("배포판에서 .NET 요구 사항을 찾을 수 없어요.");
        }
        Ok(Self {
            frameworks: options.frameworks,
            roll_forward: options.roll_forward,
        })
    }

    pub fn download_version(&self) -> Option<&Version> {
        self.frameworks
            .iter()
            .filter(|f| matches!(f.name.as_str(), DESKTOP | CORE))
            .map(|f| &f.version)
            .max()
    }

    // Delegate policies outside the stable Core/Desktop release line to the host.
    fn supports_preflight(&self) -> bool {
        matches!(
            self.roll_forward.as_deref(),
            None | Some("LatestMinor" | "Minor")
        ) && self.frameworks.iter().all(|framework| {
            framework.roll_forward.is_none()
                && matches!(framework.name.as_str(), CORE | DESKTOP)
                && framework.version.pre.is_empty()
        })
    }

    pub fn description(&self) -> String {
        describe(&self.frameworks)
    }
}

fn describe(frameworks: &[Framework]) -> String {
    [("Desktop", DESKTOP), ("Core", CORE)]
        .map(|(label, name)| {
            let mut versions: Vec<_> = frameworks
                .iter()
                .filter(|f| f.name == name)
                .map(|f| &f.version)
                .collect();
            versions.sort_unstable();
            versions.dedup();
            let list = versions
                .into_iter()
                .rev()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            format!("{label} {}", if list.is_empty() { "없음" } else { &list })
        })
        .join(" · ")
}

#[derive(Default, Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
#[cfg_attr(
    not(any(test, all(windows, target_arch = "x86_64"))),
    expect(dead_code, reason = "host observations are produced on Windows x64")
)]
pub(crate) enum Dotnet {
    #[default]
    Checking,
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    Unsupported,
    MissingHost,
    Unavailable {
        error: String,
    },
    Detected {
        executable: PathBuf,
        frameworks: Vec<Framework>,
        unparsed: Vec<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Compatibility {
    Checking,
    Unavailable,
    MissingHost,
    MissingFramework,
    Incompatible,
    Compatible,
    HostCheck,
}

impl Dotnet {
    pub fn compatibility(&self, requirements: &Requirements) -> Compatibility {
        let (installed, unparsed) = match self {
            Self::Checking => return Compatibility::Checking,
            #[cfg(not(all(windows, target_arch = "x86_64")))]
            Self::Unsupported => return Compatibility::Unavailable,
            Self::Unavailable { .. } => return Compatibility::Unavailable,
            Self::MissingHost => return Compatibility::MissingHost,
            Self::Detected {
                frameworks,
                unparsed,
                ..
            } => (frameworks, unparsed),
        };
        if !requirements.supports_preflight() {
            return Compatibility::HostCheck;
        }
        for required in &requirements.frameworks {
            let mut versions = installed
                .iter()
                .filter(|f| f.name == required.name)
                .peekable();
            let missing = versions.peek().is_none();
            if versions.any(|f| {
                f.version.pre.is_empty()
                    && f.version.major == required.version.major
                    && f.version >= required.version
            }) {
                continue;
            }
            return if !unparsed.is_empty() {
                Compatibility::Unavailable
            } else if missing {
                Compatibility::MissingFramework
            } else {
                Compatibility::Incompatible
            };
        }
        Compatibility::Compatible
    }

    pub fn description(&self) -> String {
        match self {
            Self::Checking => "확인 중".into(),
            #[cfg(not(all(windows, target_arch = "x86_64")))]
            Self::Unsupported => "Windows x64에서 확인 가능".into(),
            Self::MissingHost => "등록된 x64 .NET 호스트 없음".into(),
            Self::Unavailable { error } => format!("확인 실패 · {error}"),
            Self::Detected {
                frameworks,
                unparsed,
                ..
            } => {
                let mut text = describe(frameworks);
                if !unparsed.is_empty() {
                    text.push_str(&format!(" · 해석하지 못한 항목 {}개", unparsed.len()));
                }
                text
            }
        }
    }

    pub fn check() -> Self {
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            Self::Unsupported
        }
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            Self::installed().unwrap_or_else(|error| Self::Unavailable {
                error: format!("{error:#}"),
            })
        }
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    fn installed() -> Result<Self> {
        use std::{os::windows::process::CommandExt, process::Command};
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        let Some(executable) = super::windows::registered_dotnet_exe()? else {
            return Ok(Self::MissingHost);
        };
        let output = Command::new(&executable)
            .arg("--list-runtimes")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .into_diagnostic()
            .wrap_err(".NET 설치 정보를 읽을 수 없어요.")?;
        if !output.status.success() {
            bail!(".NET 설치 확인 실패 · {}", output.status);
        }
        Ok(Self::parse(
            executable,
            &String::from_utf8_lossy(&output.stdout),
        ))
    }

    #[cfg(any(test, all(windows, target_arch = "x86_64")))]
    pub(crate) fn parse(executable: PathBuf, list: &str) -> Self {
        let mut frameworks = Vec::new();
        let mut unparsed = Vec::new();
        for line in list.lines().filter(|line| !line.trim().is_empty()) {
            let mut fields = line.split_whitespace();
            let name = fields.next().unwrap_or_default().to_owned();
            match Version::parse(fields.next().unwrap_or_default()) {
                Ok(version) => frameworks.push(Framework {
                    name,
                    version,
                    roll_forward: None,
                }),
                Err(_) => unparsed.push(line.to_owned()),
            }
        }
        Self::Detected {
            executable,
            frameworks,
            unparsed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_registration_is_distinct_from_an_invalid_path() {
        let root = tempfile::tempdir().unwrap();
        let exe = root.path().join("dotnet.exe");
        assert_eq!(host_in(root.path()).unwrap(), None);
        host_in(std::path::Path::new("relative")).unwrap_err();
        std::fs::write(&exe, []).unwrap();
        assert_eq!(host_in(root.path()).unwrap(), Some(exe));
        let invalid = tempfile::tempdir().unwrap();
        std::fs::create_dir(invalid.path().join("dotnet.exe")).unwrap();
        host_in(invalid.path()).unwrap_err();
    }
    #[test]
    fn omitted_policy_and_single_framework_are_accepted() {
        Requirements::read(br#"{"runtimeOptions":{"framework":{"name":"Microsoft.WindowsDesktop.App","version":"10.0.0"}}}"#).unwrap();
    }
    #[test]
    fn malformed_entries_preserve_good_observations() {
        let installed = Dotnet::parse(
            "dotnet.exe".into(),
            &format!("{CORE} 10.0.1\n{DESKTOP} 10.0.2\nOther.Framework invalid"),
        );
        assert_eq!(
            installed.compatibility(&crate::runtime::Bundle::fixture().requirements),
            Compatibility::Compatible
        );
        assert!(installed.description().contains("10.0.2"));
        assert!(installed.description().contains("10.0.1"));
    }
    #[test]
    fn preflight_uses_the_bundled_requirement_and_roll_forward_mode() {
        let mut requirements = Requirements::read(
            br#"{"runtimeOptions":{"rollForward":"LatestMinor","frameworks":[
            {"name":"Microsoft.NETCore.App","version":"11.0.0"},
            {"name":"Microsoft.WindowsDesktop.App","version":"11.0.3"}]}}"#,
        )
        .unwrap();
        assert_eq!(requirements.download_version().unwrap().major, 11);
        let installed = |version: &str| {
            Dotnet::parse(
                "dotnet.exe".into(),
                &format!("{CORE} 11.0.3\n{DESKTOP} {version}"),
            )
        };
        assert_eq!(
            installed("11.0.2").compatibility(&requirements),
            Compatibility::Incompatible
        );
        assert_eq!(
            installed("11.1.0").compatibility(&requirements),
            Compatibility::Compatible
        );
        requirements.roll_forward = Some("LatestPatch".into());
        assert_eq!(
            installed("11.1.0").compatibility(&requirements),
            Compatibility::HostCheck
        );
    }
    #[test]
    fn framework_override_is_not_mistaken_for_the_global_policy() {
        let requirements = Requirements::read(
            br#"{"runtimeOptions":{"rollForward":"Minor","framework":{"name":"Microsoft.NETCore.App","version":"10.0.0","rollForward":"Disable"}}}"#
        ).unwrap();
        let installed = Dotnet::parse("dotnet.exe".into(), &format!("{CORE} 10.0.1"));
        assert_eq!(
            installed.compatibility(&requirements),
            Compatibility::HostCheck
        );
    }
    #[test]
    fn unknown_policy_defers_to_host_even_for_an_older_runtime() {
        let requirements = Requirements::read(
            br#"{"runtimeOptions":{"rollForward":"unknown","framework":{"name":"Microsoft.NETCore.App","version":"10.0.0"}}}"#
        ).unwrap();
        let installed = Dotnet::parse("dotnet.exe".into(), &format!("{CORE} 6.0.1"));
        assert_eq!(
            installed.compatibility(&requirements),
            Compatibility::HostCheck
        );
    }
    #[test]
    fn versions_and_compatibility_are_independent() {
        let requirements = crate::runtime::Bundle::fixture().requirements;
        let parse = |text: &str| Dotnet::parse("dotnet.exe".into(), text);
        let core = "Microsoft.NETCore.App 10.0.1 [C:\\Program Files]";
        for single in [core, "Microsoft.WindowsDesktop.App 10.0.1"] {
            assert_eq!(
                parse(single).compatibility(&requirements),
                Compatibility::MissingFramework
            );
        }
        for version in ["9.0.2", "11.0.0", "10.0.0-preview.1"] {
            let found = parse(&format!("{core}\n{DESKTOP} {version} [C:]"));
            assert!(found.description().contains(version));
            assert_eq!(
                found.compatibility(&requirements),
                Compatibility::Incompatible
            );
        }
        let found = parse(&format!(
            "{core}\r\n{DESKTOP} 10.0.12 [C:]\r\n{DESKTOP} 10.0.9 [C:]"
        ));
        assert_eq!(
            found.compatibility(&requirements),
            Compatibility::Compatible
        );
        assert_eq!(found.description(), "Desktop 10.0.12, 10.0.9 · Core 10.0.1");
        assert_eq!(
            parse("invalid output").compatibility(&requirements),
            Compatibility::Unavailable
        );
    }
}
