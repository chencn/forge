param(
    [Parameter(Mandatory)][ValidateSet('installers', 'portable')][string]$Phase,
    [string]$Target = 'x86_64-pc-windows-msvc'
)
$ErrorActionPreference = 'Stop'
$targets = @{
    'x86_64-pc-windows-msvc'  = @{ Platform = 'windows-x64'; WixArch = 'x64'; WslServer = 'winc-server-Linux-x86_64' }
    'aarch64-pc-windows-msvc' = @{ Platform = 'windows-arm64'; WixArch = 'arm64'; WslServer = 'winc-server-Linux-aarch64' }
}
$targetInfo = $targets[$Target]
if (-not $targetInfo) { throw "unsupported Windows target: $Target" }
$root = (Resolve-Path "$PSScriptRoot/../..").Path
$version = (& node "$PSScriptRoot/../common/version.mjs").Trim()
if ($LASTEXITCODE -ne 0) { throw 'cannot read the VERSION file' }
$config = Get-Content "$env:RUNNER_TEMP/build-config.json" -Raw | ConvertFrom-Json
if ($config.version -ne $version) { throw 'build configuration does not match the VERSION file' }
$release = "$root/target/$Target/release"
$bundle = "$release/bundle"
$stage = "$bundle/stage"
$stem = "Forge-$version-$($targetInfo.Platform)"
New-Item -ItemType Directory -Force $stage | Out-Null
foreach ($name in @('forge.exe', 'winc-pty.exe', 'conpty.dll', 'OpenConsole.exe')) {
    if (-not (Test-Path "$release/$name")) { throw "missing $name" }
    Copy-Item "$release/$name" "$stage/$name" -Force
}
foreach ($legal in @("$root/LICENSE", "$root/NOTICE")) {
    if (Test-Path -LiteralPath $legal) { Copy-Item -LiteralPath $legal -Destination $stage -Force }
}
Copy-Item "$bundle/icons/winc.ico" $stage -Force
# WSL runs bin/forge with sh, which rejects CRLF line endings however the source was checked out.
New-Item -ItemType Directory -Force "$stage/bin" | Out-Null
$launcher = [IO.File]::ReadAllText("$PSScriptRoot/forge").Replace("`r`n", "`n")
[IO.File]::WriteAllText("$stage/bin/forge", $launcher, (New-Object Text.UTF8Encoding $false))
Copy-Item "$PSScriptRoot/forge.cmd" "$stage/bin/forge.cmd" -Force
Copy-Item "$PSScriptRoot/path.ps1" $stage -Force
# Document icons for the file types, one per group of types (see installer.nsi).
New-Item -ItemType Directory -Force "$stage/icons" | Out-Null
Copy-Item "$PSScriptRoot/icons/*.ico" "$stage/icons" -Force
$wslServer = $targetInfo.WslServer
$wslServerPath = "$root/target/remote-server/$wslServer"
if (-not (Test-Path $wslServerPath)) { throw "missing $wslServer" }
Copy-Item $wslServerPath "$stage/$wslServer" -Force
if ($Phase -eq 'portable') {
    $portable = "$bundle/portable"
    New-Item -ItemType Directory -Force $portable | Out-Null
    # A data folder beside forge.exe keeps settings and state out of the user profile; the readme
    # inside also keeps Compress-Archive from dropping the folder as empty.
    New-Item -ItemType Directory -Force "$stage/data" | Out-Null
    Copy-Item "$PSScriptRoot/portable-data-readme.txt" "$stage/data/README.txt" -Force
    # Enumerate the files: installer markers never enter a portable archive.
    $portablePaths = @("$stage/forge.exe", "$stage/winc-pty.exe", "$stage/conpty.dll", "$stage/OpenConsole.exe", "$stage/$wslServer", "$stage/bin", "$stage/data")
    foreach ($legal in @("$stage/LICENSE", "$stage/NOTICE")) {
        if (Test-Path -LiteralPath $legal) { $portablePaths += $legal }
    }
    $portablePaths += "$stage/winc.ico"
    Compress-Archive -Path $portablePaths -DestinationPath "$portable/$stem-portable.zip" -Force
    return
}

New-Item -ItemType Directory -Force "$stage/nsis", "$stage/msi", "$bundle/nsis", "$bundle/msi" | Out-Null
[IO.File]::WriteAllText("$stage/nsis/winc-installation", "nsis`n")
[IO.File]::WriteAllText("$stage/msi/winc-installation", "msi`n")
$makensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
$wix = "${env:ProgramFiles(x86)}\WiX Toolset v3.14\bin"
if (-not (Test-Path $makensis) -or -not (Test-Path "$wix/candle.exe")) { throw 'NSIS 3.11 and WiX 3.14.1 are required' }
$numericVersion = (($config.msiVersion.Split('.') + @('0', '0', '0', '0'))[0..3] -join '.')
# x64 NSIS 安装包使用 Forge_<version>_x64-setup.exe 文件名。
$nsisStem = if ($targetInfo.Platform -eq 'windows-x64') { "Forge_${version}_x64" } else { $stem }
$nsis = "$bundle/nsis/$nsisStem-setup.exe"
$nsisArgs = @('/V2', '/INPUTCHARSET', 'UTF8', "/DVERSION=$version", "/DVIVERSION=$numericVersion", "/DSOURCE=$stage", "/DWSL_SERVER=$wslServer", "/DOUT_FILE=$nsis")
if ($env:WINDOWS_CERTIFICATE_THUMBPRINT) { $nsisArgs += "/DSIGN_SCRIPT=$PSScriptRoot/sign.ps1" }
& $makensis @nsisArgs "$root/release/windows/installer.nsi"
if ($LASTEXITCODE -ne 0) { throw "makensis failed with $LASTEXITCODE" }

# WiX's license dialog consumes RTF; escape the plain-text license without a new dependency.
# Forge is a private build without an open-source LICENSE file; fall back to a short notice.
$licenseText = 'Forge is a privately maintained build. No open-source license is bundled with this installer.'
if (Test-Path -LiteralPath "$root/LICENSE") {
    $licenseText = Get-Content "$root/LICENSE" -Raw
}
$license = $licenseText.Replace('\', '\\').Replace('{', '\{').Replace('}', '\}').Replace("`r", '').Replace("`n", '\par ')
[IO.File]::WriteAllText("$stage/license.rtf", "{\rtf1\ansi $license}")
$msi = "$bundle/msi/$stem.msi"
& "$wix/candle.exe" -nologo -ext WixUtilExtension -arch $targetInfo.WixArch "-dVersion=$($config.msiVersion)" "-dSource=$stage" "-dWslServer=$wslServer" -out "$stage/installer.wixobj" "$root/release/windows/installer.wxs"
if ($LASTEXITCODE -ne 0) { throw "candle failed with $LASTEXITCODE" }
& "$wix/light.exe" -nologo -ext WixUIExtension -ext WixUtilExtension -out $msi "$stage/installer.wixobj"
if ($LASTEXITCODE -ne 0) { throw "light failed with $LASTEXITCODE" }
& "$PSScriptRoot/sign.ps1" -Target $Target -FilePath @($nsis, $msi)
