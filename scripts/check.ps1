# The same checks CI runs, on this PC.
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

function Invoke-Step([string]$name, [scriptblock]$command) {
    Write-Host "`n== $name" -ForegroundColor Cyan
    & $command
    if ($LASTEXITCODE -ne 0) {
        Write-Host "`nFailed: $name" -ForegroundColor Red
        exit 1
    }
}

Invoke-Step 'Formatting' { cargo fmt --all --check }
Invoke-Step 'Lint' { cargo clippy --workspace --all-targets --locked }
Invoke-Step 'Build' { cargo build --workspace --locked }
Invoke-Step 'Test' { cargo test --workspace --locked }

Write-Host "`nAll checks passed." -ForegroundColor Green
