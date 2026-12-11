# Download the audited Dalamud assemblies used by peixiv-patch.
def main [] {
    cd ($env.FILE_PWD | path dirname)

    let profile = open crates/peixiv-patch/compatibility.json
    let files = ["Dalamud.dll" "FFXIVClientStructs.dll"]
    let digests = [$profile.dalamud_sha256 $profile.client_structs_sha256]
    let output = ".game/dalamud/stable"
    mkdir $output
    for dll in $files {
        let destination = $output | path join $dll
        let kind = $destination | path type | default ""
        if $kind != "" and $kind != "file" {
            error make {msg: $"Expected ($destination) to be a file or an unused path."}
        }
    }

    let staging = mktemp -d -p ($output | path expand)
    try {
        let zip = $staging | path join "dalamud.zip"
        http get --raw $profile.release.download_url | save --raw $zip
        ^unzip -q $zip ...$files -d $staging
        for item in ($files | zip $digests) {
            let source = $staging | path join $item.0
            let actual = open --raw $source | hash sha256
            if $actual != $item.1 {
                error make {msg: $"($item.0) does not match the audited SHA-256. Expected ($item.1), got ($actual)."}
            }
        }
        for dll in $files {
            let source = $staging | path join $dll
            let destination = $output | path join $dll
            mv --force $source $destination
            if ($source | path exists) or ($destination | path type | default "") != "file" {
                error make {msg: $"Could not install ($destination)."}
            }
        }
    } catch {|err|
        rm -r $staging
        error make {msg: $err.msg}
    }
    rm -r $staging
    print $output
}
