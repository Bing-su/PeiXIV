let data = "https://raw.githubusercontent.com/aers/FFXIVClientStructs/refs/heads/main/ida/data.yml"
let structs = "https://raw.githubusercontent.com/aers/FFXIVClientStructs/refs/heads/main/ida/ffxiv_structs.yml"
[$data, $structs] | par-each { |url|
    let filename = $url | path basename
    http get --raw $url | save -f $filename
}
