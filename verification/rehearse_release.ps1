#Requires -Version 5.1
<#
.SYNOPSIS
  Local release rehearsal script (#76).
  Verifies bad-tag rejection, missing-asset failure, dual-manifest determinism
  (WinGet + Scoop), SHA-256 verification/mismatch detection, and previous-binary
  rollback inside an isolated temp directory. Zero network or repo mutation.
#>
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot = Resolve-Path (Join-Path $PSScriptRoot '..')
$tempRoot = Join-Path ([IO.Path]::GetTempPath()) ("atlas-release-rehearsal-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tempRoot | Out-Null

function Test-ReleaseTag {
    param([string]$Tag)
    if ($Tag -notmatch '^v[0-9]+[.][0-9]+[.][0-9]+([-+][0-9A-Za-z.-]+)?$') {
        throw "Invalid release tag: $Tag"
    }
}

function Build-RehearsalManifests {
    param(
        [string]$Tag,
        [string]$DistDir,
        [string]$OutDir,
        [string]$Repository = 'dark13b/Rust-PC-Cleaner'
    )
    Test-ReleaseTag -Tag $Tag
    $required = @(
        'atlas-windows-x64.exe',
        'atlas-gui-windows-x64.exe',
        'atlas-desktop-windows-x64.exe'
    )
    foreach ($asset in $required) {
        $assetPath = Join-Path $DistDir $asset
        if (-not (Test-Path -LiteralPath $assetPath)) {
            throw "Missing release asset: $asset"
        }
    }

    $version = $Tag.TrimStart('v')
    $cliHash = (Get-FileHash -LiteralPath (Join-Path $DistDir 'atlas-windows-x64.exe') -Algorithm SHA256).Hash.ToLower()
    $guiHash = (Get-FileHash -LiteralPath (Join-Path $DistDir 'atlas-gui-windows-x64.exe') -Algorithm SHA256).Hash.ToLower()
    $desktopHash = (Get-FileHash -LiteralPath (Join-Path $DistDir 'atlas-desktop-windows-x64.exe') -Algorithm SHA256).Hash.ToLower()
    $cliUpper = $cliHash.ToUpper()
    $desktopUpper = $desktopHash.ToUpper()

    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

    $sums = "$cliHash  atlas-windows-x64.exe`n$guiHash  atlas-gui-windows-x64.exe`n$desktopHash  atlas-desktop-windows-x64.exe`n"
    [IO.File]::WriteAllText((Join-Path $OutDir 'SHA256SUMS.txt'), $sums, $utf8NoBom)

    $cliUrl = "https://github.com/$Repository/releases/download/$Tag/atlas-windows-x64.exe"
    $desktopUrl = "https://github.com/$Repository/releases/download/$Tag/atlas-desktop-windows-x64.exe"

    # Scoop manifest
    $scoopOutDir = Join-Path $OutDir 'scoop'
    New-Item -ItemType Directory -Force -Path $scoopOutDir | Out-Null
    $scoopTemplate = Get-Content -LiteralPath (Join-Path $repoRoot 'packaging/scoop/atlas.json') -Raw | ConvertFrom-Json
    $scoopTemplate.version = $version
    $scoopTemplate.architecture.'64bit'.url = @($cliUrl, $desktopUrl)
    $scoopTemplate.architecture.'64bit'.hash = @($cliHash, $desktopHash)
    $scoopTemplate | Add-Member -Force -NotePropertyName bin -NotePropertyValue @(@('atlas-windows-x64.exe', 'atlas'), @('atlas-desktop-windows-x64.exe', 'atlas-desktop'))
    $scoopTemplate | Add-Member -Force -NotePropertyName shortcuts -NotePropertyValue (,@(@('atlas-desktop-windows-x64.exe', 'ATLAS Storage Guardian')))
    $scoopJson = ($scoopTemplate | ConvertTo-Json -Depth 10) -replace "`r`n", "`n"
    [IO.File]::WriteAllText((Join-Path $scoopOutDir 'atlas.json'), $scoopJson + "`n", $utf8NoBom)

    # Dual WinGet manifests
    foreach ($pkg in @(
        @{ Name = 'ATLAS'; Url = $cliUrl; Sha = $cliUpper },
        @{ Name = 'ATLAS.Desktop'; Url = $desktopUrl; Sha = $desktopUpper }
    )) {
        $templateRoot = Join-Path $repoRoot "packaging/winget/manifests/d/dark13b/$($pkg.Name)"
        $templateDir = Get-ChildItem -LiteralPath $templateRoot -Directory |
            Sort-Object { [version]($_.Name -replace '[-+].*$', '') } -Descending |
            Select-Object -First 1 -ExpandProperty FullName
        $pkgOut = Join-Path $OutDir "winget/$($pkg.Name)/$version"
        New-Item -ItemType Directory -Force -Path $pkgOut | Out-Null
        foreach ($file in (Get-ChildItem -LiteralPath $templateDir -Filter '*.yaml' | Sort-Object Name)) {
            $content = (Get-Content -LiteralPath $file.FullName -Raw) -replace "`r`n", "`n"
            $content = $content -replace 'PackageVersion:\s*\S+', "PackageVersion: $version"
            $content = $content -replace 'InstallerUrl:\s*\S+', "InstallerUrl: $($pkg.Url)"
            $content = $content -replace 'InstallerSha256:\s*[0-9a-fA-F]{64}', "InstallerSha256: $($pkg.Sha)"
            $content = $content -replace 'ReleaseNotesUrl:\s*\S+', "ReleaseNotesUrl: https://github.com/$Repository/releases/tag/$Tag"
            $content = $content -replace '# Created for ATLAS \(Rust-PC-Cleaner\) v\S+', "# Created for ATLAS (Rust-PC-Cleaner) $Tag"
            [IO.File]::WriteAllText((Join-Path $pkgOut $file.Name), $content, $utf8NoBom)
        }
    }
}

function Verify-Checksums {
    param([string]$DistDir, [string]$SumsFile)
    $lines = Get-Content -LiteralPath $SumsFile | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
    if ($lines.Count -ne 3) { throw "Expected 3 checksum lines, got $($lines.Count)" }
    foreach ($line in $lines) {
        if ($line -notmatch '^([0-9a-f]{64})\s\s(\S+)$') {
            throw "Malformed checksum line: $line"
        }
        $expected = $Matches[1]
        $fileName = $Matches[2]
        $actual = (Get-FileHash -LiteralPath (Join-Path $DistDir $fileName) -Algorithm SHA256).Hash.ToLower()
        if ($actual -cne $expected) {
            throw "SHA-256 mismatch for ${fileName}: expected $expected, got $actual"
        }
    }
}

function Assert-Throws {
    param([string]$Label, [scriptblock]$Action)
    $threw = $false
    try {
        & $Action
    } catch {
        $threw = $true
    }
    if (-not $threw) {
        throw "Expected failure did not occur: $Label"
    }
}

try {
    # 1. Bad tag rejection
    foreach ($badTag in @('1.3.0', 'v1.3', 'release-1.3.0', 'v1.3.0;calc')) {
        Assert-Throws -Label "bad tag $badTag" -Action { Test-ReleaseTag -Tag $badTag }
    }

    # 2. Missing asset failure
    $partialDist = Join-Path $tempRoot 'dist-partial'
    New-Item -ItemType Directory -Path $partialDist | Out-Null
    [IO.File]::WriteAllText((Join-Path $partialDist 'atlas-windows-x64.exe'), 'cli-v1.4.0')
    Assert-Throws -Label 'missing release assets' -Action {
        Build-RehearsalManifests -Tag 'v1.4.0' -DistDir $partialDist -OutDir (Join-Path $tempRoot 'out-partial')
    }

    # 3. Dual-manifest determinism across two independent runs
    $dist = Join-Path $tempRoot 'dist'
    New-Item -ItemType Directory -Path $dist | Out-Null
    [IO.File]::WriteAllText((Join-Path $dist 'atlas-windows-x64.exe'), 'atlas-cli-rehearsal-binary')
    [IO.File]::WriteAllText((Join-Path $dist 'atlas-gui-windows-x64.exe'), 'atlas-gui-rehearsal-binary')
    [IO.File]::WriteAllText((Join-Path $dist 'atlas-desktop-windows-x64.exe'), 'atlas-desktop-rehearsal-binary')

    $runA = Join-Path $tempRoot 'run-a'
    $runB = Join-Path $tempRoot 'run-b'
    Build-RehearsalManifests -Tag 'v1.4.0' -DistDir $dist -OutDir $runA
    Build-RehearsalManifests -Tag 'v1.4.0' -DistDir $dist -OutDir $runB

    $filesA = Get-ChildItem -LiteralPath $runA -Recurse -File | Sort-Object { $_.FullName.Substring($runA.Length) }
    $filesB = Get-ChildItem -LiteralPath $runB -Recurse -File | Sort-Object { $_.FullName.Substring($runB.Length) }
    if ($filesA.Count -ne $filesB.Count -or $filesA.Count -lt 4) {
        throw "Unexpected manifest file count: $($filesA.Count) vs $($filesB.Count)"
    }
    for ($i = 0; $i -lt $filesA.Count; $i++) {
        $relA = $filesA[$i].FullName.Substring($runA.Length)
        $relB = $filesB[$i].FullName.Substring($runB.Length)
        if ($relA -cne $relB) { throw "Manifest path mismatch: $relA vs $relB" }
        $hA = (Get-FileHash -LiteralPath $filesA[$i].FullName -Algorithm SHA256).Hash
        $hB = (Get-FileHash -LiteralPath $filesB[$i].FullName -Algorithm SHA256).Hash
        if ($hA -cne $hB) { throw "Non-deterministic manifest output for $relA" }
    }

    # 4. SHA-256 verification and tamper detection
    Verify-Checksums -DistDir $dist -SumsFile (Join-Path $runA 'SHA256SUMS.txt')
    $tamperedDist = Join-Path $tempRoot 'dist-tampered'
    Copy-Item -Recurse -LiteralPath $dist -Destination $tamperedDist
    [IO.File]::WriteAllText((Join-Path $tamperedDist 'atlas-desktop-windows-x64.exe'), 'tampered-binary')
    Assert-Throws -Label 'tampered binary checksum mismatch' -Action {
        Verify-Checksums -DistDir $tamperedDist -SumsFile (Join-Path $runA 'SHA256SUMS.txt')
    }

    # 5. Previous-binary rollback simulation
    $installDir = Join-Path $tempRoot 'install'
    $backupDir = Join-Path $tempRoot 'backup'
    New-Item -ItemType Directory -Path $installDir, $backupDir | Out-Null
    $prevBin = Join-Path $installDir 'atlas-windows-x64.exe'
    [IO.File]::WriteAllText($prevBin, 'atlas-cli-v1.3.0-known-good')
    $prevHash = (Get-FileHash -LiteralPath $prevBin -Algorithm SHA256).Hash.ToLower()
    Copy-Item -LiteralPath $prevBin -Destination (Join-Path $backupDir 'atlas-windows-x64.exe')
    # Simulate bad upgrade + rollback
    Copy-Item -Force -LiteralPath (Join-Path $tamperedDist 'atlas-windows-x64.exe') -Destination $prevBin
    [IO.File]::WriteAllText($prevBin, 'broken-v1.4.0')
    Copy-Item -Force -LiteralPath (Join-Path $backupDir 'atlas-windows-x64.exe') -Destination $prevBin
    $restoredHash = (Get-FileHash -LiteralPath $prevBin -Algorithm SHA256).Hash.ToLower()
    if ($restoredHash -cne $prevHash) {
        throw "Rollback hash mismatch: expected $prevHash, got $restoredHash"
    }

    Write-Host "Release rehearsal passed: bad-tag rejected, missing-asset failed, $($filesA.Count) manifests deterministic, SHA-256 tamper detected, rollback restored."
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue -LiteralPath $tempRoot
}
