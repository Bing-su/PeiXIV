# Download the global and Korean FFXIV client executables.
def main [
    build?: string # Exact client build, such as 2026.11.25.0000.0000.
    --version (-v): string # Exact client build or latest. Defaults to latest.
] {
    cd ($env.FILE_PWD | path dirname)

    let requested = $version | default ($build | default "latest")
    let index = "https://raw.githubusercontent.com/WorkingRobot/ffxiv-patches/refs/heads/main"
    let executable = "ffxiv_dx11.exe"
    let files = "^" + ($executable | str escape-regex) + "$"
    let clients = [
        [region repository];
        ["global" "4e9a232b"]
        ["ko" "de199059"]
    ]

    for client in $clients {
        let resolved = if $requested == "latest" {
            http get $"($index)/repos/($client.repository).json" | get latest
        } else {
            $requested
        }
        let output = ".game" | path join $client.region $resolved
        ^xiv-dl --index-path $index download --slug $client.repository --version $resolved --output-path $output --files $files
        let path = $output | path join $executable
        if not ($path | path exists) {
            error make {msg: $"The ($client.region) patch did not produce ($path)."}
        }
        $resolved | save --raw --force ($output | path join "ffxivgame.ver")
        print $output
    }
}
