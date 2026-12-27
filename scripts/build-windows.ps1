<#
.SYNOPSIS
  Native MSVC release build of dw-sound and dw-lab for Windows 11 (x64), zipped into dist\.
.DESCRIPTION
  Needs Rust (https://rustup.rs) with the MSVC toolchain and the Visual Studio Build Tools
  ("Desktop development with C++"). ASIO support also needs LLVM (winget install LLVM.LLVM; bindgen
  uses libclang). The Steinberg ASIO SDK is downloaded on the first run.
  Run from anywhere:  powershell -File scripts\build-windows.ps1
  -NoAsio builds WASAPI only (no SDK, no LLVM).
  The web app dw-sound serves needs Node 22.12+ (winget install OpenJS.NodeJS.LTS); -NoWeb leaves it out.
#>
param([switch]$NoAsio, [switch]$NoWeb)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$target = 'x86_64-pc-windows-msvc'
rustup target add $target
if ($LASTEXITCODE -ne 0) { throw 'rustup target add failed' }

$features = @()
if (-not $NoAsio) {
    $cache = Join-Path $root 'target\asio-sdk'
    $found = Get-ChildItem -Path $cache -Recurse -Filter asio.h -ErrorAction SilentlyContinue | Where-Object { $_.Directory.Name -eq 'common' } | Select-Object -First 1
    if (-not $found) {
        New-Item -ItemType Directory -Force $cache | Out-Null
        Write-Host 'downloading the ASIO SDK from steinberg.net'
        Invoke-WebRequest -Uri 'https://www.steinberg.net/asiosdk' -OutFile "$cache\sdk.zip"
        Expand-Archive -Path "$cache\sdk.zip" -DestinationPath $cache -Force
        Remove-Item "$cache\sdk.zip"
        $found = Get-ChildItem -Path $cache -Recurse -Filter asio.h | Where-Object { $_.Directory.Name -eq 'common' } | Select-Object -First 1
    }
    $env:CPAL_ASIO_DIR = $found.Directory.Parent.FullName
    $features = @('--features', 'asio')
}

if (-not $NoWeb) {
    rustup target add wasm32-unknown-unknown
    if ($LASTEXITCODE -ne 0) { throw 'rustup target add failed' }
    Push-Location apps\web
    npm ci --no-audit --no-fund
    if ($LASTEXITCODE -ne 0) { throw 'npm ci failed' }
    npm run build
    if ($LASTEXITCODE -ne 0) { throw 'web app build failed' }
    Pop-Location
    $features += @('--features', 'web')
}

cargo build --release --locked -p digiwinds-native --bin dw-sound --target $target @features
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
cargo build --release --locked -p digiwinds-lab --target $target
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$name = "dw-sound-$version-windows-x86_64"
$stage = Join-Path $root "target\windows-package\$name"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item "target\$target\release\dw-sound.exe" $stage
Copy-Item "target\$target\release\dw-lab.exe" $stage
Copy-Item packaging\windows\README.txt $stage
Copy-Item LICENSE "$stage\LICENSE.txt"
if (Get-Command node -ErrorAction SilentlyContinue) {
    $licensed = @()
    if (-not $NoAsio) { $licensed += 'digiwinds-native/asio' }
    if (-not $NoWeb) { $licensed += 'digiwinds-native/web' }
    # cmd redirects the bytes as they are; PowerShell would write UTF-16.
    cmd /c "node scripts\third-party-licenses.mjs $target $($licensed -join ' ') > `"$stage\THIRD-PARTY-LICENSES.txt`""
    if ($LASTEXITCODE -ne 0) { throw 'collecting licence notices failed' }
} else {
    Write-Warning 'node not found: no THIRD-PARTY-LICENSES.txt, do not pass this build on'
}
if (-not $NoAsio) { Copy-Item packaging\windows\ASIO-NOTICE.txt $stage }
if (-not $NoWeb) { Copy-Item apps\web\dist\web\3rdpartylicenses.txt "$stage\web-app-licenses.txt" }

New-Item -ItemType Directory -Force dist | Out-Null
$zip = Join-Path $root "dist\$name.zip"
if (Test-Path $zip) { Remove-Item $zip }
Compress-Archive -Path $stage -DestinationPath $zip
Write-Host "built $zip"
