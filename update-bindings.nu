# Update or verify the shared FFXIV bindings.
def main [
    --revision (-r): string = "main" # FFXIVClientStructs branch, tag, or commit.
    --check # Compare against the generated bindings in the working tree.
] {
    cd $env.FILE_PWD

    let commit = if $revision =~ '^[0-9a-fA-F]{40}$' {
        $revision
    } else {
        let reference = $revision | url encode --all
        http get $"https://api.github.com/repos/aers/FFXIVClientStructs/commits/($reference)" | get sha
    }
    print --stderr $"FFXIVClientStructs commit: ($commit)"
    let upstream = $"https://raw.githubusercontent.com/aers/FFXIVClientStructs/($commit)/ida"
    let inputs = ".tmp/ffxiv-exports"
    mkdir $inputs
    for filename in ["ffxiv_structs.yml" "data.yml"] {
        http get --raw $"($upstream)/($filename)" | save --raw --force ($inputs | path join $filename)
    }

    let layouts = $inputs | path join "ffxiv_structs.yml"
    let symbols = $inputs | path join "data.yml"
    let mode = if $check { "--check" } else { "--out-dir" }
    ^cargo run --locked -p peixiv-codegen -- --symbols $symbols $mode crates/peixiv-client/src/generated $layouts
}
