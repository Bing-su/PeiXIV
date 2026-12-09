# Download the latest stable Dalamud assemblies used by peixiv-patch.
def main [] {
    cd ($env.FILE_PWD | path dirname)

    let url = "https://raw.githubusercontent.com/goatcorp/dalamud-distrib/main/latest.zip"
    let files = ["Dalamud.dll" "FFXIVClientStructs.dll"]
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
        http get --raw $url | save --raw $zip
        ^unzip -q $zip ...$files -d $staging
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
