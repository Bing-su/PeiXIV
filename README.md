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

The download script uses `unzip` to extract `Dalamud.dll` and
`FFXIVClientStructs.dll` from the current stable distribution into
`.game/dalamud/stable/`. The CLI reads both DLLs at runtime. Refreshing the
download only requires running the CLI again.

The CLI applies the field offsets and structure sizes in
`peixiv_client::ko::layouts::OVERRIDES` for Korean client build
`2026.11.25.0000.0000`. This includes inherited field copies from `AtkModule`
and `ChangeEventInterface` in `RaptureAtkModule`. It checks that the input DLLs
match and that the original layout agrees with the catalog, then reopens the
patched DLL to verify the applied layout. The new output directory contains
`FFXIVClientStructs.dll` and a `manifest.json` with the Dalamud assembly version
and the target Korean game build.

## PeiXIV desktop

`peixiv-app` is a GPUI Kit desktop launcher for the audited Korean build. Start
the game with the Korean launcher, then open PeiXIV and select **Dalamud 실행**.
PeiXIV checks the running executable and uses the prepared Korean Dalamud
runtime. The window follows the loader and Dalamud logs. This version uses an
isolated profile with plugins disabled for each session.
Select a game folder to check the installation path and build while the game is closed.
Use **진단 내보내기** to save a JSON file with the current game detection,
Dalamud version, last launch status, and excerpts from that launch's logs.
You can attach the file to a support chat.

Build the diagnostic window with `cargo run --locked -p peixiv-app`. Desktop
build prerequisites are listed in the [GPUI Kit installation guide](https://gpui-kit.com/docs/installation/).

On Windows x64, use Git, CMake 4.2 or later, and the Visual Studio 2026 C++
toolchain to prepare a runnable release:

```sh
cargo build --locked --release -p peixiv-app
```

Each Windows release build checks the stable Dalamud feed and asset metadata.
It reuses the prepared bundle while those inputs and the build tooling stay the
same. When they change, the build prepares the new bundle, builds the native
boot DLL, and places the verified Korean patch in `runtime/`. The Korean game
build comes from the patch manifest. A new Korean game layout needs updated
bindings before it can be packaged.

Running Dalamud requires the [.NET 10 Desktop Runtime (x64)](https://dotnet.microsoft.com/en-us/download/dotnet/10.0)
to be installed on Windows. PeiXIV runs the injector with the registered x64 .NET
installation. The .NET host checks the required frameworks before running the
injector's managed code. Dalamud uses standard .NET host discovery inside the
game process.

For a local build, the Cargo message `PeiXIV release files:` reports the directory
containing `runtime/` and `assets/`. Distribute both directories together with
`peixiv.exe`. The GitHub Actions release workflow puts all three at the root
of `peixiv-x86_64-pc-windows-msvc.zip`. PeiXIV stores its session settings and logs
under `%LOCALAPPDATA%/PeiXIV`.
