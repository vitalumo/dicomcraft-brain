# Writes THIRD-PARTY.txt, the open-source licence notice for everything built into the viewer:
#   1. every Rust crate of the Windows build (cargo metadata): the licence / notice files shipped in
#      the crate. A crate that ships no licence file gets the standard text from the Rust toolchain
#      (share\doc\rust\licenses) with the authors from its Cargo.toml as copyright holders.
#   2. the Rust standard library (the toolchain's COPYRIGHT-library.html, as plain text)
#   3. the MinGW-w64 runtime and libgcc linked into the program (licenses\MinGW-w64-runtime.txt,
#      GCC Runtime Library Exception)
# A text that several entries share word for word is printed once in the appendix and referenced.
# Usage: third-party.ps1 -Out <path> [-Cargo <cargo.exe>]
param(
    [Parameter(Mandatory = $true)][string]$Out,
    [string]$Cargo = 'cargo'
)
$ErrorActionPreference = 'Stop'
$app = Split-Path $PSScriptRoot -Parent

function Read-Text([string]$path) {
    [IO.File]::ReadAllText($path, [Text.Encoding]::UTF8).Replace("`r`n", "`n").Replace("`r", "`n").Trim()
}
# whitespace-insensitive key, so the same licence with different line breaks counts as one
$sha = [Security.Cryptography.SHA256]::Create()
function Get-TextKey([string]$t) {
    $n = [regex]::Replace($t, '\s+', ' ').Trim()
    [BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($n)))
}
function Get-Title([string]$t) {
    $lines = @($t -split "`n" | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    $first = $lines[0]
    # a bare licence name says little: add the copyright line so the appendix entries can be told apart
    $copy = $lines | Where-Object { $_ -cmatch '^Copyright\b' -and $_ -notmatch '\[yyyy\]|\{yyyy\}|<year>' } | Select-Object -First 1
    if ($copy -and $first -cnotmatch '^Copyright\b') { $first = "$first - $copy" }
    if ($first.Length -gt 90) { $first = $first.Substring(0, 90) + '...' }
    $first
}

$rustc = Join-Path (Split-Path $Cargo -Parent) 'rustc.exe'
if (-not (Test-Path $rustc)) { $rustc = 'rustc' }
# the toolchain that builds the program: GNU links the MinGW runtime, MSVC does not
$triple = ((& $rustc -vV) | Where-Object { $_ -like 'host:*' } | Select-Object -First 1) -replace '^host:\s*', ''
if (-not $triple) { $triple = 'x86_64-pc-windows-gnu' }
$isGnu = $triple -like '*-gnu'
Push-Location $app
try {
    $meta = & $Cargo metadata --format-version 1 --filter-platform $triple | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
}
finally { Pop-Location }
$sysroot = (& $rustc --print sysroot).Trim()
$stdLic = Join-Path $sysroot 'share\doc\rust\licenses'
$std = @{}
foreach ($id in 'MIT', 'Apache-2.0', 'BSD-2-Clause', 'ISC', 'OFL-1.1', 'Unicode-3.0', 'GCC-exception-3.1') {
    $f = Join-Path $stdLic "$id.txt"
    if (Test-Path $f) { $std[$id] = Read-Text $f }
}
foreach ($id in 'MIT', 'Apache-2.0') {
    if (-not $std[$id]) { throw "표준 라이선스 원문이 없습니다: $stdLic\$id.txt" }
}
$cc0 = @'
CC0 1.0 Universal (Public Domain Dedication)

The person who associated a work with this deed has dedicated the work to the public domain by
waiving all of his or her rights to the work worldwide under copyright law, including all related
and neighboring rights, to the extent allowed by law. No copyright or licence notice is required.
Full legal code: https://creativecommons.org/publicdomain/zero/1.0/legalcode
'@

$used = @{}
foreach ($n in $meta.resolve.nodes) { $used[$n.id] = $true }
$pkgs = $meta.packages | Where-Object { $used[$_.id] -and $_.name -ne 'dicom-viewer' } | Sort-Object name, version
$licRe = '^(LICEN[CS]E|COPYING|NOTICE|COPYRIGHT|UNLICENSE|OFL|UFL)|licen[cs]e[^\\]*\.(txt|md)$'

# --- collect: entries (title, licence line, source, files) ---
$entries = New-Object System.Collections.ArrayList
$bsl = $null
foreach ($p in $pkgs) {
    $dir = Split-Path $p.manifest_path -Parent
    $found = @(Get-ChildItem $dir -Recurse -File -Depth 2 | Where-Object {
            $_.Name -match $licRe -and $_.FullName.Substring($dir.Length) -notmatch '\\(tests?|benches|examples|target)\\'
        } | Sort-Object FullName)
    $files = New-Object System.Collections.ArrayList
    foreach ($f in $found) {
        $t = Read-Text $f.FullName
        if ($t) { [void]$files.Add(@{ name = $f.FullName.Substring($dir.Length + 1); text = $t }) }
        if (-not $bsl -and $t -match '^Boost Software License') { $bsl = $t }
    }
    [void]$entries.Add(@{ pkg = $p; files = $files; rootFile = [bool]($found | Where-Object { $_.DirectoryName -eq $dir }) })
}
# crates without a licence file of their own: standard texts
$authorsOf = {
    param($p)
    $a = @($p.authors | ForEach-Object { ($_ -replace '\s*<[^>]*>', '').Trim() } | Where-Object { $_ })
    if ($a.Count -gt 0) { $a -join ', ' } else { "The $($p.name) developers" }
}
foreach ($e in $entries) {
    if ($e.rootFile) { continue }
    $p = $e.pkg
    $expr = "$($p.license)"
    $who = & $authorsOf $p
    $note = '(패키지에 라이선스 파일이 없어 표준 원문을 실었습니다. 저작권자는 패키지 정보의 저작자입니다.)'
    if ($expr -match 'MIT') {
        $t = $std['MIT'] -replace 'Copyright \(c\) <year> <copyright holders>', "Copyright (c) $who"
        [void]$e.files.Add(@{ name = "MIT $note"; text = $t })
    }
    if ($expr -match 'Apache-2\.0') { [void]$e.files.Add(@{ name = "Apache-2.0 (Copyright $who) $note"; text = $std['Apache-2.0'] }) }
    if ($expr -match 'BSL-1\.0' -and $bsl) { [void]$e.files.Add(@{ name = "BSL-1.0 (Copyright $who) $note"; text = $bsl }) }
    if ($expr -match 'CC0-1\.0') { [void]$e.files.Add(@{ name = 'CC0-1.0'; text = $cc0.Trim() }) }
    foreach ($id in 'BSD-2-Clause', 'ISC', 'Unicode-3.0', 'OFL-1.1') {
        if ($expr -match [regex]::Escape($id) -and $std[$id] -and -not ($e.files | Where-Object { $_.text -eq $std[$id] })) {
            [void]$e.files.Add(@{ name = "$id $note"; text = $std[$id] })
        }
    }
    if ($e.files.Count -eq 0) { Write-Warning "라이선스 원문을 찾지 못했습니다: $($p.name) $($p.version) [$expr]" }
}

# --- the Rust standard library ---
$stdHtml = Join-Path $sysroot 'share\doc\rust\COPYRIGHT-library.html'
$stdText = $null
if (Test-Path $stdHtml) {
    $h = [IO.File]::ReadAllText($stdHtml, [Text.Encoding]::UTF8)
    $t = [regex]::Replace($h, '(?is)<(br|/p|/div|/li|/h[1-6]|/pre|/ul)\s*/?>', "`n")
    $t = [regex]::Replace($t, '(?is)<li[^>]*>', '- ')
    $t = [regex]::Replace($t, '(?s)<[^>]+>', '')
    $t = [System.Net.WebUtility]::HtmlDecode($t)
    $t = (($t -split "`r?`n") | ForEach-Object { $_.TrimEnd() }) -join "`n"
    $stdText = $t
}
$mingw = Join-Path $PSScriptRoot 'licenses\MinGW-w64-runtime.txt'
[void]$entries.Add(@{
        pkg     = [pscustomobject]@{ name = 'Rust 표준 라이브러리 (std, core, alloc 등)'; version = (& $rustc --version).Trim(); license = 'Apache-2.0 OR MIT (일부 구성 요소는 아래 고지 참조)'; repository = 'https://github.com/rust-lang/rust'; authors = @('The Rust Project Developers') }
        files   = [System.Collections.ArrayList]@(@{ name = 'COPYRIGHT-library (Rust 툴체인에 들어 있는 고지)'; text = $(if ($stdText) { $stdText } else { 'Copyright (c) The Rust Project Developers. Apache-2.0 OR MIT.' }) }, @{ name = 'MIT'; text = $std['MIT'] -replace 'Copyright \(c\) <year> <copyright holders>', 'Copyright (c) The Rust Project Developers' }, @{ name = 'Apache-2.0'; text = $std['Apache-2.0'] })
        special = $true
    })
$rtFiles = New-Object System.Collections.ArrayList
if (Test-Path $mingw) { [void]$rtFiles.Add(@{ name = 'MinGW-w64 runtime licence (COPYING.MinGW-w64-runtime.txt)'; text = Read-Text $mingw }) }
if ($std['GCC-exception-3.1']) { [void]$rtFiles.Add(@{ name = 'libgcc: GPL-3.0 with the GCC Runtime Library Exception 3.1'; text = $std['GCC-exception-3.1'] }) }
if ($isGnu) {
[void]$entries.Add(@{
        pkg     = [pscustomobject]@{ name = 'MinGW-w64 런타임 (winpthreads, CRT), libgcc'; version = ''; license = 'MinGW-w64 runtime licence (MIT/BSD 계열), GPL-3.0 + GCC Runtime Library Exception'; repository = 'https://www.mingw-w64.org/'; authors = @('the mingw-w64 project', 'Free Software Foundation') }
        files   = $rtFiles
        special = $true
    })
}

$slicer = Join-Path $PSScriptRoot 'licenses\3D-Slicer-License.txt'
if (Test-Path $slicer) {
    [void]$entries.Add(@{
            pkg     = [pscustomobject]@{ name = '3D Slicer 볼륨 렌더링 프리셋 (CT 전달함수 수치)'; version = '5.8.1'; license = '3D Slicer License (BSD 계열)'; repository = 'https://github.com/Slicer/Slicer'; authors = @('The Brigham and Women''s Hospital, Inc. and the 3D Slicer contributors') }
            files   = [System.Collections.ArrayList]@(@{ name = '3D Slicer License'; text = Read-Text $slicer })
            special = $true
        })
}

# --- texts shared by several entries go to the appendix ---
# repeated Apache-2.0 texts inside the standard library notice are replaced by a reference too
$apacheRe = '(?s)Apache License\s+Version 2\.0, January 2004.*?END OF TERMS AND CONDITIONS(\s*APPENDIX: How to apply the Apache License.*?limitations under the License\.)?'
$count = @{}
foreach ($e in $entries) { foreach ($f in $e.files) { $k = Get-TextKey $f.text; $f.key = $k; $count[$k] = 1 + [int]$count[$k] } }
$apxNo = @{}
$apx = New-Object System.Collections.ArrayList
$apacheKey = Get-TextKey $std['Apache-2.0']
$apxNo[$apacheKey] = 1
[void]$apx.Add(@{ title = 'Apache License, Version 2.0'; text = $std['Apache-2.0'] })
foreach ($e in $entries) {
    foreach ($f in $e.files) {
        if ($count[$f.key] -ge 2 -and -not $apxNo.ContainsKey($f.key)) {
            [void]$apx.Add(@{ title = (Get-Title $f.text); text = $f.text })
            $apxNo[$f.key] = $apx.Count
        }
    }
}

# --- write ---
$sb = New-Object Text.StringBuilder
$line = '=' * 78
[void]$sb.AppendLine('DICOM 뷰어 - 공개 소프트웨어 라이선스 고지 (Open Source Software Notice)')
[void]$sb.AppendLine('')
[void]$sb.AppendLine('이 프로그램(dicom-viewer.exe, dicom-viewer-basic.exe)에는 아래 공개 소프트웨어가 들어 있습니다.')
[void]$sb.AppendLine('각 소프트웨어의 저작권은 해당 저작권자에게 있으며, 각 라이선스 조건에 따라 사용·배포합니다.')
[void]$sb.AppendLine('여러 라이선스 중 고를 수 있는 경우(예: "MIT OR Apache-2.0")에도 패키지에 들어 있는 라이선스 파일을 모두 실었습니다.')
[void]$sb.AppendLine('여러 항목에 글자 그대로 같은 전문은 한 번만 맨 뒤 [부록 A-번호]에 싣고 각 항목에서 그 번호를 가리킵니다.')
[void]$sb.AppendLine('한글 글꼴은 Windows에 설치된 맑은 고딕을 사용하며 함께 배포하지 않습니다.')
[void]$sb.AppendLine('')
[void]$sb.AppendLine('This program includes the open-source software listed below. Copyright in each component belongs to')
[void]$sb.AppendLine('its respective holders; each is used and redistributed under the licence terms reproduced here.')
[void]$sb.AppendLine('')
[void]$sb.AppendLine("목차 / Contents ($($entries.Count) 항목)")
$i = 0
foreach ($e in $entries) {
    $i++
    [void]$sb.AppendLine(("{0,4}. {1} {2} - {3}" -f $i, $e.pkg.name, $e.pkg.version, $e.pkg.license).TrimEnd())
}
[void]$sb.AppendLine("     부록 A-1 ~ A-$($apx.Count): 공통 라이선스 전문")
$i = 0
foreach ($e in $entries) {
    $i++
    $p = $e.pkg
    [void]$sb.AppendLine('')
    [void]$sb.AppendLine($line)
    [void]$sb.AppendLine(("{0}. {1} {2}" -f $i, $p.name, $p.version).TrimEnd())
    [void]$sb.AppendLine("라이선스 / License: $($p.license)")
    $src = if ($p.repository) { $p.repository } else { "https://crates.io/crates/$($p.name)/$($p.version)" }
    [void]$sb.AppendLine("출처 / Source: $src")
    $who = & $authorsOf $p
    [void]$sb.AppendLine("저작자 / Authors: $who")
    [void]$sb.AppendLine($line)
    foreach ($f in $e.files) {
        [void]$sb.AppendLine('')
        [void]$sb.AppendLine("--- $($f.name) ---")
        if ($apxNo.ContainsKey($f.key)) {
            [void]$sb.AppendLine("(전문: 부록 A-$($apxNo[$f.key]) $($apx[$apxNo[$f.key] - 1].title))")
        }
        elseif ($e.special) {
            [void]$sb.AppendLine([regex]::Replace($f.text, $apacheRe, '(Apache License 2.0 전문: 부록 A-1)'))
        }
        else {
            [void]$sb.AppendLine($f.text)
        }
    }
}
[void]$sb.AppendLine('')
[void]$sb.AppendLine($line)
[void]$sb.AppendLine('부록 / Appendix: 공통 라이선스 전문')
[void]$sb.AppendLine($line)
$n = 0
foreach ($a in $apx) {
    $n++
    [void]$sb.AppendLine('')
    [void]$sb.AppendLine("[부록 A-$n] $($a.title)")
    [void]$sb.AppendLine('-' * 78)
    [void]$sb.AppendLine($a.text)
}
$text = [regex]::Replace($sb.ToString().Replace("`r`n", "`n"), "`n{3,}", "`n`n").Replace("`n", "`r`n")
[IO.File]::WriteAllText($Out, $text, (New-Object Text.UTF8Encoding $true))
Write-Host ("THIRD-PARTY.txt: 항목 {0}개, 부록 {1}개, {2:N0} 글자" -f $entries.Count, $apx.Count, $text.Length)
