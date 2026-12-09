# Korean Native Binding Audit

This audit covers build `2026.11.25.0000.0000`. The Korean binding generator uses
the `ffxiv_structs.yml` export that matches the ClientStructs revision and
SHA-256 recorded in the [Korean profile](../crates/peixiv-codegen/profiles/ko.yml).
For types with Korean layout corrections, the metadata and Rust views share the
same list of verified fields. Compile-time checks compare the shared native
types used by those fields with their definitions in the global bindings.

`HandleHudInitialized` writes `1` to the `AtkModule::IsHudInitialized` byte in
both clients. The global instruction at RVA `0x6aac12` writes at offset
`0x82e1`, and the Korean instruction at RVA `0x6a8082` writes at offset
`0x82d1`. The Korean `AtkModule` is `0x82e0` bytes. The profile and generated
bindings use the Korean offset `0x82d1`.

The generated bindings passed the workspace tests and the Windows x64 compile
check. The generator rejected a YAML export with a modified array length.
Compilation also failed as expected when a shared enum value used by a Korean
field was changed in the global bindings.
