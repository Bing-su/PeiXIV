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
