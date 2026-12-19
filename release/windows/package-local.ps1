# Builds the local Windows NSIS installer only, without WiX, Linux helpers, or CI build config.
#
# 本地打包用法（在仓库任意目录下执行）：
#
#   1) 只打安装包（不生成更新清单，适合纯本地测试）：
#        pwsh release/windows/package-local.ps1
#      产物：dist/Forge_<VERSION>_x64-setup.exe
#
#   2) 同时生成线上升级用的 latest.json（沿用 Forge 1.x 的升级地址和 minisign 公钥）：
#        $env:TAURI_SIGNING_PRIVATE_KEY = 'D:\app\code\forge\.tmp\forge.key'
#        $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ''   # 旧私钥未设密码时留空；有密码则填实际密码
#        pwsh release/windows/package-local.ps1
#      产物：dist/Forge_<VERSION>_x64-setup.exe + dist/latest.json
#
#      TAURI_SIGNING_PRIVATE_KEY 可填 forge.key 的文件路径，也可直接贴 forge.key 内容（base64；
#      与 GitHub Actions 里 TAURI_SIGNING_PRIVATE_KEY Secret 的格式相同）。TAURI_SIGNING_PRIVATE_KEY
#      和 TAURI_SIGNING_PRIVATE_KEY_PASSWORD 只是当前 PowerShell 会话的环境变量，不会写入任何文件。
#      签名脚本 release/common/forge-latest.mjs 会先核对私钥推导出的公钥是否等于 Forge 更新公钥
#      （crates/winc-app/src/updates.rs 的 FORGE_PUBLIC_KEY），不匹配直接报错，不会生成 latest.json。
#      私钥文件不要放进仓库跟踪范围：仓库根目录 .tmp/ 和 .gitignore 里已屏蔽 *.key 等密钥文件。
#      发布时必须把 dist/latest.json 与安装包一起上传到 GitHub Release 的同一个 tag 下。
param(
    [string]$Target = 'x86_64-pc-windows-msvc',
    [string]$OutputDirectory = ''
)
$ErrorActionPreference = 'Stop'
if ($Target -ne 'x86_64-pc-windows-msvc') {
    throw "only the local x86_64 Windows installer is supported: $Target"
}
$root = (Resolve-Path "$PSScriptRoot/../..").Path
$version = (Get-Content "$root/VERSION" -Raw).Trim()
if (-not $version) { throw 'VERSION is empty' }
$release = "$root/target/$Target/release"
if (-not (Test-Path "$release/forge.exe")) {
    if ($Target -eq 'x86_64-pc-windows-msvc' -and (Test-Path "$root/target/release/forge.exe")) {
        $release = "$root/target/release"
    } else {
        throw "missing $release/forge.exe"
    }
}
$bundle = "$release/bundle"
$stage = "$bundle/stage-local"
$outDir = if ($OutputDirectory) { $OutputDirectory } else { "$root/dist" }
# 沿用 Forge 1.x（Tauri）的安装包文件名。
$stem = "Forge_${version}_x64"

foreach ($name in @('forge.exe', 'winc-pty.exe')) {
    if (-not (Test-Path "$release/$name")) { throw "missing $release/$name" }
}
if (-not (Test-Path "$release/conpty.dll") -or -not (Test-Path "$release/OpenConsole.exe")) {
    & "$PSScriptRoot/conpty.ps1" -Destination $release -Target $Target
}
if (-not (Test-Path "$bundle/icons/winc.ico")) {
    New-Item -ItemType Directory -Force "$bundle/icons" | Out-Null
    Copy-Item "$root/crates/winc-app/assets/winc.ico" "$bundle/icons/winc.ico" -Force
}

if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage, "$stage/bin", "$stage/icons", "$stage/nsis" | Out-Null
foreach ($name in @('forge.exe', 'winc-pty.exe', 'conpty.dll', 'OpenConsole.exe')) {
    Copy-Item "$release/$name" "$stage/$name" -Force
}
foreach ($legal in @("$root/LICENSE", "$root/NOTICE")) { if (Test-Path $legal) { Copy-Item $legal $stage -Force } }
Copy-Item "$bundle/icons/winc.ico" $stage -Force
$launcher = [IO.File]::ReadAllText("$PSScriptRoot/winc").Replace("`r`n", "`n")
[IO.File]::WriteAllText("$stage/bin/winc", $launcher, (New-Object Text.UTF8Encoding $false))
Copy-Item "$PSScriptRoot/winc.cmd" "$stage/bin/winc.cmd" -Force
Copy-Item "$PSScriptRoot/path.ps1" $stage -Force
Copy-Item "$PSScriptRoot/icons/*.ico" "$stage/icons" -Force
[IO.File]::WriteAllText("$stage/nsis/winc-installation", "nsis`n")

$nsisArgs = @('/V2', '/INPUTCHARSET', 'UTF8', "/DVERSION=$version")
$numeric = ($version -replace '-.*$', '').Split('.')
$numeric = @($numeric) + @('0', '0', '0', '0')
$numericVersion = ($numeric[0..3] -join '.')
$nsisArgs += "/DVIVERSION=$numericVersion"
$nsisArgs += "/DSOURCE=$stage"

$watch = "$root/target/x86_64-unknown-linux-musl/release/winc-watch"
if (Test-Path $watch) {
    Copy-Item $watch "$stage/winc-watch" -Force
} else {
    $nsisArgs += '/DSKIP_WATCH'
    Write-Host 'winc-watch not found; packaging Windows-only installer without the WSL helper'
}

New-Item -ItemType Directory -Force $outDir, "$bundle/nsis" | Out-Null
$output = "$outDir/$stem-setup.exe"
if (Test-Path $output) { Remove-Item $output -Force }
$nsisArgs += "/DOUT_FILE=$output"
$makensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
if (-not (Test-Path $makensis)) { throw 'NSIS 3.x is required (makensis.exe not found)' }
& $makensis @nsisArgs "$PSScriptRoot/installer.nsi"
if ($LASTEXITCODE -ne 0) { throw "makensis failed with $LASTEXITCODE" }
Copy-Item $output "$bundle/nsis/$stem-setup.exe" -Force
# 沿用旧版升级模式：生成 Tauri 格式的 latest.json（minisign 签名，公钥与 Forge 1.x 相同）。
if ($env:TAURI_SIGNING_PRIVATE_KEY) {
    & node "$PSScriptRoot/../common/forge-latest.mjs" --installer $output --output "$outDir/latest.json"
    if ($LASTEXITCODE -ne 0) { throw 'cannot sign latest.json' }
    Write-Host "Signed $outDir/latest.json"
} else {
    Write-Host 'TAURI_SIGNING_PRIVATE_KEY is not set; skipped latest.json (updates will not see this build)'
    $localKey = "$root/.tmp/forge.key"
    if (Test-Path $localKey) {
        Write-Host "Found local key at $localKey; to also generate latest.json run:"
        Write-Host "  `$env:TAURI_SIGNING_PRIVATE_KEY = '$localKey'"
        Write-Host "  `$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ''"
        Write-Host '  pwsh release/windows/package-local.ps1'
    }
}
Write-Host "Built $output"