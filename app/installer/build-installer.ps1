# Builds the Windows installer: dist\Dicomcraft-neurospine-Setup-<version>.exe
#   1. release build with the analysis module          -> dicom-viewer.exe
#   2. release build without it (--no-default-features) -> dicom-viewer-basic.exe
#   3. licence notice with full texts (third-party.ps1)  -> THIRD-PARTY.txt
#   4. NSIS                                             -> the installer
# Run from anywhere:  powershell -ExecutionPolicy Bypass -File app\installer\build-installer.ps1
$ErrorActionPreference = 'Stop'

$app = Split-Path $PSScriptRoot -Parent
$cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
if (-not (Test-Path $cargo)) { $cargo = 'cargo' }
$makensis = $env:NSIS_MAKENSIS
if (-not $makensis) { $makensis = Join-Path $env:USERPROFILE 'devtools\nsis-3.10\makensis.exe' }
if (-not (Test-Path $makensis)) { throw "makensis.exe를 찾을 수 없습니다 (NSIS_MAKENSIS 환경 변수로 지정하세요): $makensis" }

$version = (Select-String -Path (Join-Path $app 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
Write-Host "버전 $version"

Push-Location $app
try {
    # target folders from app\.cargo\config.toml (ASCII paths; the GNU linker cannot use the project path)
    $mainTarget = 'C:\Users\BUMIN\cargo-target\pacsplusdv'
    $coreTarget = 'C:\Users\BUMIN\cargo-target\pacsplusdv-core'
    # another PC: DV_TARGET_ROOT=<ASCII folder> puts both builds under it (e.g. an MSVC toolchain
    # PC, where RUSTFLAGS="-C target-feature=+crt-static" avoids needing the VC++ runtime)
    if ($env:DV_TARGET_ROOT) {
        $mainTarget = Join-Path $env:DV_TARGET_ROOT 'rel'
        $coreTarget = Join-Path $env:DV_TARGET_ROOT 'core'
    }

    $env:CARGO_TARGET_DIR = $mainTarget
    & $cargo build --release
    $code = $LASTEXITCODE
    Remove-Item Env:CARGO_TARGET_DIR
    if ($code -ne 0) { throw 'release build failed' }
    $env:CARGO_TARGET_DIR = $coreTarget
    & $cargo build --release --no-default-features
    $code = $LASTEXITCODE
    Remove-Item Env:CARGO_TARGET_DIR
    if ($code -ne 0) { throw 'basic release build failed' }

    $stage = Join-Path $env:TEMP 'DicomViewer-stage'
    if ($env:DV_TARGET_ROOT) { $stage = Join-Path $env:DV_TARGET_ROOT 'stage' }
    if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
    New-Item -ItemType Directory $stage | Out-Null
    Copy-Item (Join-Path $mainTarget 'release\dicom-viewer.exe') (Join-Path $stage 'dicom-viewer.exe')
    Copy-Item (Join-Path $coreTarget 'release\dicom-viewer.exe') (Join-Path $stage 'dicom-viewer-basic.exe')
    Copy-Item (Join-Path $PSScriptRoot 'app.ico') $stage
    # text files with a UTF-8 byte order mark so the installer and Notepad show Korean correctly
    foreach ($t in 'notice-ko.txt', 'README-ko.txt') {
        $text = [IO.File]::ReadAllText((Join-Path $PSScriptRoot $t), [Text.Encoding]::UTF8)
        [IO.File]::WriteAllText((Join-Path $stage $t), $text.Replace("`r`n", "`n").Replace("`n", "`r`n"), (New-Object Text.UTF8Encoding $true))
    }
    # the licence (repo root) with a UTF-8 BOM and CRLF so the installer page shows Korean correctly
    $lic = [IO.File]::ReadAllText((Join-Path $app '..\LICENSE.txt'), [Text.Encoding]::UTF8)
    [IO.File]::WriteAllText((Join-Path $stage 'LICENSE.txt'), $lic.Replace("`r`n", "`n").Replace("`n", "`r`n"), (New-Object Text.UTF8Encoding $true))

    # open-source licence notice with the full licence texts (crates, Rust standard library, MinGW runtime)
    & (Join-Path $PSScriptRoot 'third-party.ps1') -Out (Join-Path $stage 'THIRD-PARTY.txt') -Cargo $cargo

    $dist = Join-Path $app 'dist'
    New-Item -ItemType Directory $dist -Force | Out-Null
    $out = Join-Path $dist "Dicomcraft-neurospine-Setup-$version.exe"
    & $makensis /V2 /INPUTCHARSET UTF8 "/DVERSION=$version" "/DSTAGE=$stage" "/DOUTFILE=$out" (Join-Path $PSScriptRoot 'DicomViewer.nsi')
    if ($LASTEXITCODE -ne 0) { throw 'makensis failed' }
    $hash = (Get-FileHash $out -Algorithm SHA256).Hash
    "$hash  Dicomcraft-neurospine-Setup-$version.exe" | Out-File (Join-Path $dist "Dicomcraft-neurospine-Setup-$version.sha256.txt") -Encoding ascii
    Write-Host "완료: $out"
    Write-Host "SHA-256: $hash"
}
finally {
    Pop-Location
}
