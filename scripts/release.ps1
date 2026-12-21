$ErrorActionPreference = 'Stop'
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { "$env:USERPROFILE\.rustup" }
$root = Split-Path $PSScriptRoot
# Keeps the builder's username and folders out of the exe.
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-Ctarget-feature=+crt-static'
    "--remap-path-prefix=$cargoHome=cargo"
    "--remap-path-prefix=$rustupHome=rustup"
    "--remap-path-prefix=$root=postmortem"
) -join [char]0x1f
Push-Location $root
try {
    cargo build --release -p postmortem-app
    if ($LASTEXITCODE) { throw 'The build failed.' }
    $exe = "$root\target\release\Postmortem.exe"
    $text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe))
    if ($text -match [regex]::Escape($env:USERPROFILE)) { throw 'The exe contains your user folder.' }
    if ($text -match '(?i)vcruntime140\.dll|ws2_32\.dll|winhttp\.dll|wininet\.dll') { throw "The exe needs $($Matches[0])." }
    "Built $exe"
} finally { Pop-Location }
