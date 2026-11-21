# Vérifications à lancer avant chaque commit : format, lints stricts, tests.
# Usage : powershell -ExecutionPolicy Bypass -File .\check.ps1
$ErrorActionPreference = 'Stop'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location $PSScriptRoot

cargo fmt --all --check
if ($LASTEXITCODE -ne 0) { throw "cargo fmt : formatage à corriger (lancer 'cargo fmt --all')" }

cargo clippy --workspace --all-targets -- -D warnings
if ($LASTEXITCODE -ne 0) { throw "cargo clippy : avertissements à corriger" }

cargo test --workspace
if ($LASTEXITCODE -ne 0) { throw "cargo test : échec" }

Write-Host "OK : fmt + clippy + tests" -ForegroundColor Green
