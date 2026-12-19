param(
    [Parameter(Mandatory)]
    [ValidateSet('stage-binaries', 'apply-binaries', 'stage-installers', 'apply-installers')]
    [string]$Phase,
    [string]$Target = 'x86_64-pc-windows-msvc'
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/../..").Path
$release = "$root/target/$Target/release"
$bundle = "$release/bundle"

function Expand-Signed([string]$SignedDir, [string]$OutDir) {
    if (Test-Path $OutDir) { Remove-Item -Recurse -Force $OutDir }
    New-Item -ItemType Directory -Force $OutDir | Out-Null
    $zips = @(Get-ChildItem -Path $SignedDir -Filter '*.zip' -File -ErrorAction SilentlyContinue)
    if ($zips.Count -gt 0) {
        foreach ($zip in $zips) {
            Expand-Archive -Path $zip.FullName -DestinationPath $OutDir -Force
        }
    } else {
        Copy-Item -Path "$SignedDir/*" -Destination $OutDir -Recurse -Force
    }
}

function Copy-SignedFile([string]$SearchRoot, [string]$Filter, [string]$DestDir) {
    $found = @(Get-ChildItem -Path $SearchRoot -Filter $Filter -File -Recurse)
    if ($found.Count -ne 1) {
        throw "expected exactly 1 signed file matching '$Filter' in '$SearchRoot', found $($found.Count)"
    }
    Copy-Item -Path $found[0].FullName -Destination (Join-Path $DestDir $found[0].Name) -Force
}

switch ($Phase) {
    'stage-binaries' {
        $dir = Join-Path $env:RUNNER_TEMP 'unsigned-binaries'
        if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
        New-Item -ItemType Directory -Force $dir | Out-Null
        foreach ($name in @('forge.exe', 'winc-pty.exe')) {
            Copy-Item -Path "$release/$name" -Destination "$dir/$name" -Force
        }
    }
    'apply-binaries' {
        $extracted = Join-Path $env:RUNNER_TEMP 'signed-binaries-extracted'
        Expand-Signed (Join-Path $env:RUNNER_TEMP 'signed-binaries') $extracted
        foreach ($name in @('forge.exe', 'winc-pty.exe')) {
            Copy-SignedFile $extracted $name $release
        }
    }
    'stage-installers' {
        $dir = Join-Path $env:RUNNER_TEMP 'unsigned-installers'
        if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
        New-Item -ItemType Directory -Force $dir | Out-Null
        $files = @(Get-ChildItem "$bundle/nsis/*-setup.exe", "$bundle/msi/*.msi" -File)
        if ($files.Count -ne 2) {
            throw "expected 2 Windows installers to stage for SignPath, found $($files.Count)"
        }
        foreach ($file in $files) {
            Copy-Item -Path $file.FullName -Destination (Join-Path $dir $file.Name) -Force
        }
    }
    'apply-installers' {
        $extracted = Join-Path $env:RUNNER_TEMP 'signed-installers-extracted'
        Expand-Signed (Join-Path $env:RUNNER_TEMP 'signed-installers') $extracted
        Copy-SignedFile $extracted '*-setup.exe' "$bundle/nsis"
        Copy-SignedFile $extracted '*.msi' "$bundle/msi"
    }
}
