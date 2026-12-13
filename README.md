# PeiXIV

## Generate client bindings

```sh
nu scripts/update-bindings.nu --region global
nu scripts/update-bindings.nu --region ko
```

The global target is the default and uses FFXIVClientStructs `main`. The Korean
target defaults to the audited revision in its profile and checks the layout
export's SHA-256. Use `--check` to compare generated files and `--revision` to
select an upstream ref.

`peixiv_client::ko::layouts` publishes the audited sizes and field offsets for
types in the Korean profile. Other types use the upstream catalog.
`peixiv_client::ko::native` generates Rust views of existing objects in memory.
The views expose audited fields with a representable Rust type and reserve the
remaining bytes. Compile-time checks verify the global native definitions used
by those fields. The IDA symbol table describes the global executable.

## Download client executables

```sh
nu scripts/download-clients.nu
```

The script uses `xiv-dl` to download `ffxiv_dx11.exe` for both regions into
`.game/<region>/<build>/`. See the [Korean binding audit](docs/korean-binding-audit.md)
for the verified input and the HUD offset correction.

## Patch Dalamud for the audited Korean build

```sh
nu scripts/download-dalamud.nu
cargo run -p peixiv-patch -- --input-dir .game/dalamud/stable --output-dir <new-output-dir>
```

The download script and the Windows release build use the distribution ZIP
pinned in [compatibility.json](crates/peixiv-patch/compatibility.json). The script
extracts both managed DLLs into `.game/dalamud/stable/` and checks their SHA-256
digests before replacing any local files. The patch CLI also checks the
original DLLs against the profile.

The CLI applies the field offsets and structure sizes in
`peixiv_client::ko::layouts::OVERRIDES`, including inherited field copies
from `AtkModule` and `ChangeEventInterface` in `RaptureAtkModule`.
It applies the Korean signatures recorded in the profile and the Excel language
patches in [excel.rs](crates/peixiv-patch/src/excel.rs).
The CLI reopens both DLLs to verify the changes before publishing
`Dalamud.dll`, `FFXIVClientStructs.dll`, and `manifest.json` with the Dalamud
assembly version and target Korean game build.

### Update the compatibility profile

1. For a new Korean executable, update the audited bindings and copy their
   game build and executable SHA-256 into the profile after verifying the
   layouts and signatures against the new executable.
2. For a new Dalamud release, record the versioned distribution ZIP URL and
   the assembly versions and SHA-256 digests of its original DLLs. Recheck
   the `KeyState` literals and the generated ClientStructs addresses. Write
   signature patterns as space-separated hex bytes or `??`. A ClientStructs
   `relative_offset` points to four wildcard bytes in the unpadded pattern.
   Leave it out when the match is the address. In [excel.rs](crates/peixiv-patch/src/excel.rs),
   check the Excel lookup targets and call counts. Re-audit the two sheet-name
   local slots in `TryResolveFixedAutoTranslation`.
3. Run the download and patch commands above, verify that each replacement
   resolves to the intended address on the audited executable, then check
   initialization, keyboard input, and the server info bar on Windows. Verify
   Korean Excel text, including map links and auto-translation entries backed
   by sheets such as `ClassJob`, `PlaceName`, and `Mount`.

## PeiXIV desktop

`peixiv-app` is a GPUI Kit desktop launcher for the audited Korean build. Start
the game with the Korean launcher, then open PeiXIV and select **Dalamud 실행**.
PeiXIV checks the running executable and uses the prepared Korean Dalamud
runtime. Extract the ZIP to a folder you can write to. Next to `peixiv.exe`,
`dalamud/` holds settings and installed plugins, and `sessions/run-*/logs/`
holds loader and Dalamud logs for each launch. Keep these directories when
updating in place, or move the entire folder to take them with you. Each folder
can connect to one running game at a time. `sessions/active.json` records
the profile reservation and the location of the most recent logs.

PeiXIV reports the outcome of each launch request. A completed loader does
not guarantee that Dalamud finished initializing. If Boot is already loaded,
PeiXIV leaves the existing logs intact and skips the loader. If initialization
failed, restart the game before trying again. Within the current window,
switching games preserves the restart warning for each affected process.
Reopening PeiXIV starts in the
idle state and keeps the latest logs available.

The launcher checks installed .NET runtimes against the bundled requirements.
For version policies it cannot evaluate, it leaves the decision to the .NET
host at launch and shows that the check is pending in diagnostics.

Open **설정** to select a game folder, check its build while the game is
closed, or return to automatic detection. A selection limits detection to that
installation. The selection and optional minimize-on-loader-completion setting
are saved next to the executable in `peixiv-settings.json`. Each window locks
`peixiv-settings.lock` and updates only the setting being changed. Settings also links
to the Dalamud profile and plugins folders once they exist.
If the file cannot be read, choose a folder or explicitly enable automatic
detection before launching. During recovery PeiXIV backs up the existing file to a unique
`peixiv-settings-*.bak` before replacing it. Each window runs one background
save at a time. Closing the window waits for pending writes. If a save fails,
your choice remains in effect for the current window. Closing shows the warning
in Settings, even on repeated close requests. Choose **다시 저장** to retry the
unsaved settings in one write or **저장하지 않고 종료** to discard them and exit.

Open **진단** to copy a summary with a failure label and no raw loader output,
or use **진단 내보내기**
to save a JSON file with current game detection, .NET runtime versions,
Dalamud version, the last launch request in this window, and log excerpts.
The log source includes its own PID and run ID. The `logs_from_last_request`
flag distinguishes new logs from an earlier session even when both requests
target the same process. The report also records the failure category and
separate settings read and write errors.
You can attach the file to a support chat.

Run the desktop app with `cargo run --locked -p peixiv-app`. Desktop
build prerequisites are listed in the [GPUI Kit installation guide](https://gpui-kit.com/docs/installation/).

On Windows x64, use Git, CMake 4.2 or later, and the Visual Studio 2026 C++
toolchain to prepare a runnable release:

```sh
cargo build --locked --release -p peixiv-app
```

Each Windows release build checks the compatibility profile and asset metadata.
It reuses the prepared bundle while those inputs and the build tooling stay the
same. When they change, the build prepares the new bundle, builds the native
boot DLL from the pinned Dalamud tag, and places the verified Korean patch in
`runtime/`. The Korean game build comes from the patch manifest.

Running Dalamud requires the [.NET 10 Desktop Runtime (x64)](https://dotnet.microsoft.com/en-us/download/dotnet/10.0)
to be installed on Windows. At startup PeiXIV compares the registered x64 host's
runtime inventory against the requirements in `Dalamud.runtimeconfig.json`.
Diagnostics retains incompatible versions and distinguishes inspection errors
from missing runtimes.
If prompted, install the Windows x64 Desktop Runtime from Microsoft and select
**설치 후 다시 확인** without closing PeiXIV. PeiXIV runs the injector with the registered x64 .NET
installation. The .NET host checks the required frameworks before running the
injector's managed code. Dalamud uses standard .NET host discovery inside the
game process.

For a local build, the Cargo message `PeiXIV release files:` reports the directory
containing `runtime/` and `assets/`. Distribute both directories together with
`peixiv.exe`. The GitHub Actions release workflow puts all three at the root
of `peixiv-x86_64-pc-windows-msvc.zip`.
