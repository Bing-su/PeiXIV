# PeiXIV

## Generate client bindings

```sh
nu update-bindings.nu --region global
nu update-bindings.nu --region ko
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
nu download-clients.nu
```

The script uses `xiv-dl` to download `ffxiv_dx11.exe` for both regions into
`.game/<region>/<build>/`. See the [Korean binding audit](docs/korean-binding-audit.md)
for the verified input and the HUD offset correction.
