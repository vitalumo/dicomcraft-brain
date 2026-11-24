# Builds the Windows installer: dist\DicomViewer-Setup-<version>.exe
#   1. release build with the analysis module          -> dicom-viewer.exe
#   2. release build without it (--no-default-features) -> dicom-viewer-basic.exe
#   3. licence list of every bundled component          -> THIRD-PARTY.txt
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

    & $cargo build --release
    if ($LASTEXITCODE -ne 0) { throw 'release build failed' }
    $env:CARGO_TARGET_DIR = $coreTarget
    & $cargo build --release --no-default-features
    $code = $LASTEXITCODE
    Remove-Item Env:CARGO_TARGET_DIR
    if ($code -ne 0) { throw 'basic release build failed' }

    $stage = Join-Path $env:TEMP 'DicomViewer-stage'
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

    # licence list from cargo metadata (only what is built for Windows)
    $meta = & $cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-gnu | ConvertFrom-Json
    $used = @{}
    foreach ($n in $meta.resolve.nodes) { $used[$n.id] = $true }
    $lines = @('DICOM 뷰어에 포함된 공개 소프트웨어 (이름 버전 - 라이선스 - 출처)', '')
    foreach ($p in ($meta.packages | Where-Object { $used[$_.id] -and $_.name -ne 'dicom-viewer' } | Sort-Object name, version)) {
        $lic = if ($p.license) { $p.license } else { '(라이선스 파일 참조)' }
        $src = if ($p.repository) { $p.repository } else { "https://crates.io/crates/$($p.name)" }
        $lines += "$($p.name) $($p.version) - $lic - $src"
    }
    $lines += ''
    $lines += '각 라이선스의 전문은 위 출처에서 확인할 수 있습니다. 한글 글꼴은 Windows에 설치된 맑은 고딕을 사용하며 함께 배포하지 않습니다.'
    [IO.File]::WriteAllLines((Join-Path $stage 'THIRD-PARTY.txt'), $lines, (New-Object Text.UTF8Encoding $true))

    $dist = Join-Path $app 'dist'
    New-Item -ItemType Directory $dist -Force | Out-Null
    $out = Join-Path $dist "DicomViewer-Setup-$version.exe"
    & $makensis /V2 /INPUTCHARSET UTF8 "/DVERSION=$version" "/DSTAGE=$stage" "/DOUTFILE=$out" (Join-Path $PSScriptRoot 'DicomViewer.nsi')
    if ($LASTEXITCODE -ne 0) { throw 'makensis failed' }
    $hash = (Get-FileHash $out -Algorithm SHA256).Hash
    "$hash  DicomViewer-Setup-$version.exe" | Out-File (Join-Path $dist "DicomViewer-Setup-$version.sha256.txt") -Encoding ascii
    Write-Host "완료: $out"
    Write-Host "SHA-256: $hash"
}
finally {
    Pop-Location
}
