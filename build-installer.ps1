# Builds the Larp Browser installer: dist\LarpBrowserSetup.exe (+ dist\latest.json for automatic updates)
#   powershell -ExecutionPolicy Bypass -File .\build-installer.ps1
# For updates: upload both files (e.g. to GitHub Releases), give the installer's
# download address with -DownloadUrl, and put latest.json's address in
# Larp -> Ustawienia -> Aktualizacje.
# latest.json is signed with the update key (Ed25519). Larp accepts only updates
# signed with the key whose public half is in update-key.pub. The secret key stays
# on this computer (default: %USERPROFILE%\.larp-signing\update-key.secret) - keep a backup.
param(
    [string]$DownloadUrl = "https://TWOJ-SERWER/LarpBrowserSetup.exe",
    [string]$SigningKey = "$env:USERPROFILE\.larp-signing\update-key.secret"
)
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

Write-Host "1/2 Budowanie przegladarki (release)..."
cargo build --release -p larp-browser --bins
if ($LASTEXITCODE -ne 0) { exit 1 }

Write-Host "2/2 Budowanie instalatora..."
cargo build --release -p larp-installer
if ($LASTEXITCODE -ne 0) { exit 1 }

New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item target\release\LarpBrowserSetup.exe dist\LarpBrowserSetup.exe -Force
$size = [math]::Round((Get-Item dist\LarpBrowserSetup.exe).Length / 1MB, 2)

# Signed update manifest
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if (-not (Test-Path $SigningKey)) {
    Write-Host "Brak klucza podpisu ($SigningKey) - latest.json NIE powstal (Larp odrzuci niepodpisana aktualizacje)."
    Write-Host "Nowy klucz: target\release\larp-sign.exe keygen <plik-sekretny> update-key.pub  (potem zbuduj ponownie)"
} else {
    & target\release\larp-sign.exe sign $SigningKey $version $DownloadUrl dist\LarpBrowserSetup.exe dist\latest.json
    if ($LASTEXITCODE -ne 0) { exit 1 }
}
Write-Host "Gotowe: dist\LarpBrowserSetup.exe ($size MB), dist\latest.json (wersja $version)"
