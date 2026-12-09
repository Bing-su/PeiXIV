# Update or verify the FFXIV bindings for a client region.
def main [
    --revision (-r): string # FFXIVClientStructs branch, tag, or commit.
    --region: string = "global" # Client region (global or ko).
    --check # Compare against the generated bindings in the working tree.
] {
    cd ($env.FILE_PWD | path dirname)

    let output = match $region {
        "global" => "crates/peixiv-client/src/generated"
        "ko" => "crates/peixiv-client/src/ko"
        _ => { error make {msg: "region must be global or ko"} }
    }
    let default_revision = if $region == "ko" {
        open crates/peixiv-codegen/profiles/ko.yml | get upstream_revision
    } else {
        "main"
    }
    let requested_revision = $revision | default $default_revision
    let commit = if $requested_revision =~ '^[0-9a-fA-F]{40}$' {
        $requested_revision
    } else {
        let reference = $requested_revision | url encode --all
        http get $"https://api.github.com/repos/aers/FFXIVClientStructs/commits/($reference)" | get sha
    }
    print --stderr $"FFXIVClientStructs commit: ($commit)"
    let upstream = $"https://raw.githubusercontent.com/aers/FFXIVClientStructs/($commit)/ida"
    let inputs = ".tmp/ffxiv-exports"
    mkdir $inputs
    let filenames = if $region == "global" { ["ffxiv_structs.yml" "data.yml"] } else { ["ffxiv_structs.yml"] }
    for filename in $filenames {
        http get --raw $"($upstream)/($filename)" | save --raw --force ($inputs | path join $filename)
    }

    let layouts = $inputs | path join "ffxiv_structs.yml"
    let symbol_args = if $region == "global" { ["--symbols" ($inputs | path join "data.yml")] } else { [] }
    let mode = if $check { "--check" } else { "--out-dir" }
    ^cargo run --locked -p peixiv-codegen -- --region $region ...$symbol_args $mode $output $layouts
}
