#requires -Version 5.1
<#
.SYNOPSIS
Forge 本地发版脚本（Windows x64，自用）。

.DESCRIPTION
在本地完成一次可验证的 Windows 发布构建，不需要推送 Git 或触发 GitHub Actions：
  1. 编译 winc / winc-pty、生成图标、编译 WSL watcher（winc-watch）；
  2. 生成 NSIS 安装包 dist/Forge_<VERSION>_x64-setup.exe；
  3. 用旧版 Forge 1.x 的更新私钥签名并生成 dist/latest.json；
  4. 生成便携版 dist/Forge-<VERSION>-windows-x64-portable.zip；
  5. 用源码里的 FORGE_PUBLIC_KEY 重新校验 latest.json 的 minisign 签名和 URL；
  6. 生成 dist/SHA256SUMS 和 dist/release-local-report.json。

默认使用本机已有的 .tmp/forge.key 和 .tmp/forge.key.pub（不会被 Git 跟踪），也支持环境变量：
  $env:TAURI_SIGNING_PRIVATE_KEY = 'D:\app\code\forge\.tmp\forge.key'
  $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ''   # 旧私钥未设密码时留空，有密码则填实际密码
  pwsh .\scripts\release-local.ps1

也可以显式指定密钥：
  pwsh .\scripts\release-local.ps1 -KeyPath .\.tmp\forge.key -KeyPassword ''

说明：
  * 本机若只有 x86_64-pc-windows-gnu 工具链，也能生成本地安装包；GitHub CI 仍会用 MSVC 重新构建。
  * 本机未安装 WiX 3.14 时不生成 MSI（CI 会生成）；NSIS 安装包、便携包和 latest.json 会正常生成。
  * 脚本不会运行会改写本机文件关联/卸载注册表的 verify.ps1；需要完整安装验证时请在干净的测试机或
    Windows 沙箱中运行 release/windows/verify.ps1。
  * 私钥内容不会打印、不会写入 dist 或报告文件。

.PARAMETER SkipBuild
跳过 Rust release 编译，直接复用 target/release 下已有产物。缺少 winc-watch 时仍会报错。

.PARAMETER SkipTests
保留参数；当前默认不运行测试。传入 -RunTests 时才会运行发布相关的轻量测试。

.PARAMETER RunTests
额外运行 winc-config 和 updates 相关测试。

.PARAMETER Unsigned
只生成安装包和便携包，不生成 latest.json（用于纯本地测试）。

.PARAMETER KeyPath
TAURI_SIGNING_PRIVATE_KEY 私钥文件路径；默认取环境变量或 .tmp/forge.key。

.PARAMETER KeyPassword
TAURI_SIGNING_PRIVATE_KEY_PASSWORD 密码；不传时沿用当前环境变量或空密码。

.EXAMPLE
pwsh .\scripts\release-local.ps1

.EXAMPLE
pwsh .\scripts\release-local.ps1 -SkipBuild -RunTests
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [switch]$SkipTests,
    [switch]$RunTests,
    [switch]$Unsigned,
    [string]$KeyPath = '',
    [string]$KeyPassword = ''
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
# 脚本位于 scripts/，仓库根目录是上一级。
$root = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $root

function Write-Step([string]$Message) {
    Write-Host "`n=== $Message ===" -ForegroundColor Cyan
}

function Fail([string]$Message) {
    throw $Message
}

function Assert-Tool([string]$Name) {
    if (-not (Get-Command $Name -ErrorAction SilentlyContinue)) {
        Fail "缺少命令：$Name"
    }
}

function Invoke-Checked([string]$Label, [scriptblock]$Script) {
    & $Script
    if ($LASTEXITCODE -ne 0) {
        Fail "$Label 失败（exit $LASTEXITCODE）"
    }
}

function Get-FileSha256([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Write-Utf8NoBom([string]$Path, [string]$Text) {
    [IO.File]::WriteAllText($Path, $Text, (New-Object Text.UTF8Encoding $false))
}

$version = (Get-Content -LiteralPath (Join-Path $root 'VERSION') -Raw).Trim()
if ($version -notmatch '^\d+\.\d+\.\d+([-.][0-9A-Za-z.-]+)?$') {
    Fail "VERSION 内容不是有效版本号：$version"
}
$installerName = "Forge_${version}_x64-setup.exe"
$portableName = "Forge-${version}-windows-x64-portable.zip"
$outDir = Join-Path $root 'dist'
$latestPath = Join-Path $outDir 'latest.json'
$installerPath = Join-Path $outDir $installerName
$portablePath = Join-Path $outDir $portableName
$sumsPath = Join-Path $outDir 'SHA256SUMS'
$reportPath = Join-Path $outDir 'release-local-report.json'

if (-not $env:RUNNER_TEMP) {
    $env:RUNNER_TEMP = [IO.Path]::GetTempPath()
}

Write-Host "Forge 本地发版：v$version" -ForegroundColor Green

# ---------------------------------------------------------------------------
# 预检
# ---------------------------------------------------------------------------
Write-Step '预检工具链与密钥安全边界'
Assert-Tool 'node'
Assert-Tool 'cargo'
$makensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
if (-not (Test-Path -LiteralPath $makensis)) {
    $nsisCmd = Get-Command 'makensis.exe' -ErrorAction SilentlyContinue
    if ($nsisCmd) {
        $makensis = $nsisCmd.Source
    } else {
        Fail '缺少 NSIS 3.x（未找到 makensis.exe）'
    }
}
Write-Host "Node: $(& node --version)"
Write-Host "Cargo: $(& cargo --version)"
Write-Host "NSIS: $makensis"

$rustHost = ''
$rustcVersion = & rustc -vV 2>$null
if ($LASTEXITCODE -eq 0) {
    $hostLine = $rustcVersion | Where-Object { $_ -like 'host: *' } | Select-Object -First 1
    if ($hostLine) { $rustHost = $hostLine.Substring(6).Trim() }
}
if ($rustHost -and $rustHost -ne 'x86_64-pc-windows-msvc') {
    Write-Host "提示：本机 Rust host 为 $rustHost；本地安装包将用该工具链构建，CI 仍使用 MSVC。"
}

# 防止私钥/构建产物被误提交。
if (Get-Command git -ErrorAction SilentlyContinue) {
    & git check-ignore -q 'dist'
    if ($LASTEXITCODE -ne 0) {
        Fail 'dist/ 未被 .gitignore 忽略，请先检查 .gitignore，避免发布产物被误提交'
    }
    $trackedKey = & git ls-files --error-unmatch '.tmp/forge.key' 2>$null
    if ($LASTEXITCODE -eq 0) {
        Fail '.tmp/forge.key 已被 Git 跟踪，请立即从索引移除并轮换密钥'
    }
    if (Test-Path -LiteralPath (Join-Path $root '.tmp/forge.key')) {
        & git check-ignore -q '.tmp/forge.key'
        if ($LASTEXITCODE -ne 0) {
            Fail '.tmp/forge.key 未被 .gitignore 忽略，拒绝继续'
        }
    }
    if (Test-Path -LiteralPath (Join-Path $root '.tmp/forge.key.pub')) {
        & git check-ignore -q '.tmp/forge.key.pub'
        if ($LASTEXITCODE -ne 0) {
            Fail '.tmp/forge.key.pub 未被 .gitignore 忽略，拒绝继续'
        }
    }
}

# 读取源码里钉死的更新公钥，后面用它独立验签。
$updatesSource = [IO.File]::ReadAllText((Join-Path $root 'crates/winc-app/src/updates.rs'))
$pubMatch = [regex]::Match($updatesSource, 'const\s+FORGE_PUBLIC_KEY\s*:\s*&str\s*=\s*"([^"]+)"')
if (-not $pubMatch.Success) {
    Fail '无法从 crates/winc-app/src/updates.rs 读取 FORGE_PUBLIC_KEY'
}
$publicKeyBase64 = $pubMatch.Groups[1].Value

if (-not $Unsigned) {
    if ($KeyPath) {
        if (-not (Test-Path -LiteralPath $KeyPath)) {
            Fail "找不到私钥文件：$KeyPath"
        }
        $resolvedKeyPath = (Resolve-Path -LiteralPath $KeyPath).Path
        $repoPrefix = $root.TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
        if ($resolvedKeyPath.StartsWith($repoPrefix, [StringComparison]::OrdinalIgnoreCase) -and (Get-Command git -ErrorAction SilentlyContinue)) {
            $relativeKey = $resolvedKeyPath.Substring($repoPrefix.Length).Replace('\', '/')
            & git check-ignore -q $relativeKey
            if ($LASTEXITCODE -ne 0) {
                Fail "私钥文件位于仓库内但未被 .gitignore 忽略：$relativeKey"
            }
        }
        $env:TAURI_SIGNING_PRIVATE_KEY = $resolvedKeyPath
    } elseif ([string]::IsNullOrWhiteSpace($env:TAURI_SIGNING_PRIVATE_KEY)) {
        $localKey = Join-Path $root '.tmp/forge.key'
        if (-not (Test-Path -LiteralPath $localKey)) {
            Fail '找不到更新私钥：请设置 TAURI_SIGNING_PRIVATE_KEY，或放到 .tmp/forge.key，或使用 -Unsigned'
        }
        $env:TAURI_SIGNING_PRIVATE_KEY = $localKey
    }
    if ($PSBoundParameters.ContainsKey('KeyPassword')) {
        $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = $KeyPassword
    }
    if (-not $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) {
        $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ''
    }
    Write-Host '更新签名私钥：已配置（内容不显示）'
} else {
    $env:TAURI_SIGNING_PRIVATE_KEY = ''
    Write-Host '已选择 -Unsigned：本次不会生成 latest.json。' -ForegroundColor Yellow
}

$configPath = Join-Path $env:RUNNER_TEMP 'forge-local-build-config.json'
Invoke-Checked '生成发布配置' { & node (Join-Path $root 'release/common/config.mjs') --output $configPath }
$config = Get-Content -LiteralPath $configPath -Raw | ConvertFrom-Json
if ($config.version -ne $version) {
    Fail "release/common/config.mjs 返回版本 $($config.version)，与 VERSION=$version 不一致"
}

# ---------------------------------------------------------------------------
# 编译
# ---------------------------------------------------------------------------
$releaseDir = Join-Path $root 'target/release'
$bundleDir = Join-Path $releaseDir 'bundle'
$watchTarget = 'x86_64-unknown-linux-musl'
$watchPath = Join-Path $root "target/$watchTarget/release/winc-watch"

if (-not $SkipBuild) {
    Write-Step '编译 Rust release（winc + winc-pty）'
    Invoke-Checked 'cargo build --release' { & cargo build --release --locked -p winc -p winc-pty }

    Write-Step '生成应用图标'
    Invoke-Checked '生成图标' { & cargo xtask icons 'target/release/bundle/icons' }

    Write-Step "编译 WSL watcher（$watchTarget）"
    if (Get-Command rustup -ErrorAction SilentlyContinue) {
        $installedTargets = @(& rustup target list --installed)
        if ($LASTEXITCODE -ne 0) {
            Fail '无法读取 rustup 已安装目标'
        }
        if ($installedTargets -notcontains $watchTarget) {
            Write-Host "安装 Rust 目标 $watchTarget ..."
            Invoke-Checked "rustup target add $watchTarget" { & rustup target add $watchTarget }
        }
    }
    $oldMuslLinker = $env:CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER
    try {
        $env:CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER = 'rust-lld'
        Invoke-Checked 'cargo build winc-watch' {
            & cargo build --release --locked --target $watchTarget -p winc-watch
        }
    } finally {
        $env:CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER = $oldMuslLinker
    }
}

if (-not (Test-Path -LiteralPath (Join-Path $releaseDir 'forge.exe'))) {
    Fail "缺少 target/release/forge.exe；请去掉 -SkipBuild 先编译"
}
if (-not (Test-Path -LiteralPath (Join-Path $releaseDir 'winc-pty.exe'))) {
    Fail "缺少 target/release/winc-pty.exe；请去掉 -SkipBuild 先编译"
}
if (-not (Test-Path -LiteralPath $watchPath)) {
    Fail "缺少 target/$watchTarget/release/winc-watch；请去掉 -SkipBuild 先编译 WSL watcher"
}

if ($RunTests -and -not $SkipTests) {
    Write-Step '运行发布相关轻量测试'
    Invoke-Checked 'winc-config 测试' { & cargo test --locked -p winc-config }
    Invoke-Checked 'updates 测试' { & cargo test --locked -p winc-app --lib updates }
}

# ---------------------------------------------------------------------------
# 打包 + 签名
# ---------------------------------------------------------------------------
Write-Step '清理 dist 中的旧本地发版产物'
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
foreach ($old in @($installerName, $portableName, 'latest.json', 'SHA256SUMS', 'release-local-report.json')) {
    $oldPath = Join-Path $outDir $old
    if (Test-Path -LiteralPath $oldPath) {
        Remove-Item -LiteralPath $oldPath -Force
    }
}

Write-Step '打包 NSIS 安装包并生成签名 latest.json'
& (Join-Path $root 'release/windows/package-local.ps1') -Target 'x86_64-pc-windows-msvc'
if (-not (Test-Path -LiteralPath $installerPath)) {
    Fail "未生成安装包：$installerPath"
}
if (-not $Unsigned -and -not (Test-Path -LiteralPath $latestPath)) {
    Fail "未生成 latest.json：$latestPath"
}

Write-Step '打包便携版 zip'
$portableStage = Join-Path $bundleDir 'stage-portable-local'
if (Test-Path -LiteralPath $portableStage) {
    Remove-Item -LiteralPath $portableStage -Recurse -Force
}
New-Item -ItemType Directory -Force -Path (Join-Path $portableStage 'bin'), (Join-Path $portableStage 'data') | Out-Null
foreach ($name in @('forge.exe', 'winc-pty.exe', 'conpty.dll', 'OpenConsole.exe')) {
    $source = Join-Path $releaseDir $name
    if (-not (Test-Path -LiteralPath $source)) {
        Fail "缺少便携版文件：$source"
    }
    Copy-Item -LiteralPath $source -Destination $portableStage -Force
}
Copy-Item -LiteralPath $watchPath -Destination (Join-Path $portableStage 'winc-watch') -Force
$legalFiles = @()
foreach ($legalName in @('LICENSE', 'NOTICE')) {
    $legalSource = Join-Path $root $legalName
    if (Test-Path -LiteralPath $legalSource) {
        Copy-Item -LiteralPath $legalSource -Destination $portableStage -Force
        $legalFiles += (Join-Path $portableStage $legalName)
    }
}

$launcher = [IO.File]::ReadAllText((Join-Path $root 'release/windows/forge')).Replace("`r`n", "`n")
Write-Utf8NoBom (Join-Path $portableStage 'bin/forge') $launcher
Copy-Item -LiteralPath (Join-Path $root 'release/windows/forge.cmd') -Destination (Join-Path $portableStage 'bin/forge.cmd') -Force
Copy-Item -LiteralPath (Join-Path $root 'release/windows/portable-data-readme.txt') -Destination (Join-Path $portableStage 'data/README.txt') -Force

$icon = Join-Path $bundleDir 'icons/winc.ico'
if (-not (Test-Path -LiteralPath $icon)) {
    $icon = Join-Path $root 'crates/winc-app/assets/winc.ico'
}
if (-not (Test-Path -LiteralPath $icon)) {
    Fail '缺少 winc.ico，无法打包便携版'
}
Copy-Item -LiteralPath $icon -Destination (Join-Path $portableStage 'winc.ico') -Force

$portableDir = Join-Path $bundleDir 'portable'
New-Item -ItemType Directory -Force -Path $portableDir | Out-Null
$bundlePortableZip = Join-Path $portableDir $portableName
if (Test-Path -LiteralPath $bundlePortableZip) {
    Remove-Item -LiteralPath $bundlePortableZip -Force
}
$compressPaths = @(
    (Join-Path $portableStage 'forge.exe'),
    (Join-Path $portableStage 'winc-pty.exe'),
    (Join-Path $portableStage 'conpty.dll'),
    (Join-Path $portableStage 'OpenConsole.exe'),
    (Join-Path $portableStage 'winc-watch'),
    (Join-Path $portableStage 'bin'),
    (Join-Path $portableStage 'data'),
    (Join-Path $portableStage 'winc.ico')
) + $legalFiles
Compress-Archive -Path $compressPaths -DestinationPath $bundlePortableZip -Force
Copy-Item -LiteralPath $bundlePortableZip -Destination $portablePath -Force

# 校验便携包结构和关键内容，避免出现空包/漏文件。
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead($portablePath)
try {
    $zipEntries = @($zip.Entries | ForEach-Object { $_.FullName.Replace('\', '/') })
    $requiredEntries = @('forge.exe', 'winc-pty.exe', 'conpty.dll', 'OpenConsole.exe', 'winc-watch', 'bin/forge', 'data/README.txt', 'winc.ico')
    foreach ($required in $requiredEntries) {
        if ($zipEntries -notcontains $required) {
            Fail "便携包缺少条目：$required"
        }
    }
    if ($zipEntries | Where-Object { $_ -like '*winc-installation*' }) {
        Fail '便携包中混入了安装器标记文件 winc-installation'
    }
} finally {
    $zip.Dispose()
}

# 同步 bundle 布局，便于后续手工检查或复用 release/common 脚本。
$updatesDir = Join-Path $bundleDir 'updates'
New-Item -ItemType Directory -Force -Path $updatesDir | Out-Null
if (-not $Unsigned -and (Test-Path -LiteralPath $latestPath)) {
    Copy-Item -LiteralPath $latestPath -Destination (Join-Path $updatesDir 'latest.json') -Force
}

# ---------------------------------------------------------------------------
# 独立验签 latest.json
# ---------------------------------------------------------------------------
$latestCheck = $null
if (-not $Unsigned) {
    Write-Step '校验 latest.json（源码公钥、安装包字节、双平台键）'
    $verifyScript = Join-Path $env:RUNNER_TEMP 'forge-local-verify-latest.mjs'
    $verifyCode = @'
import { createHash, createPublicKey, verify } from "node:crypto";
import { readFileSync } from "node:fs";
import { basename } from "node:path";

const [manifestPath, installerPath, publicKeyBase64, expectedVersion] = process.argv.slice(2);
if (!manifestPath || !installerPath || !publicKeyBase64 || !expectedVersion) {
  throw new Error("verify usage: manifest installer publicKeyBase64 expectedVersion");
}
const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
if (manifest.version !== expectedVersion) {
  throw new Error(`latest.json version ${manifest.version} != ${expectedVersion}`);
}
const expectedFile = basename(installerPath);
const expectedUrl = `https://github.com/chencn/forge/releases/download/v${expectedVersion}/${expectedFile}`;
const platforms = manifest.platforms ?? {};
for (const key of ["windows-x86_64-nsis", "windows-x86_64"]) {
  if (!platforms[key]) throw new Error(`latest.json missing platform ${key}`);
}
for (const [key, entry] of Object.entries(platforms)) {
  if (entry.url !== expectedUrl) throw new Error(`${key}: unexpected url ${entry.url}`);
  if (entry.url !== platforms["windows-x86_64-nsis"].url) throw new Error(`${key}: url mismatch`);
  if (!entry.signature) throw new Error(`${key}: empty signature`);
}

const pubText = Buffer.from(publicKeyBase64, "base64").toString("utf8");
const pubLines = pubText.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
const pubLine = pubLines.find((line) => !line.startsWith("untrusted comment:"));
if (!pubLine) throw new Error("cannot parse public key");
const pubBytes = Buffer.from(pubLine, "base64");
if (pubBytes.length !== 42 || pubBytes.subarray(0, 2).toString("latin1") !== "Ed") {
  throw new Error("unexpected public key bytes");
}
const pubKeyId = pubBytes.subarray(2, 10);
const pub = createPublicKey({
  key: Buffer.concat([Buffer.from("302a300506032b6570032100", "hex"), pubBytes.subarray(10, 42)]),
  format: "der",
  type: "spki",
});

const asset = readFileSync(installerPath);
const digest = createHash("blake2b512").update(asset).digest();
for (const [key, entry] of Object.entries(platforms)) {
  const box = Buffer.from(entry.signature, "base64").toString("utf8").split(/\r?\n/).filter(Boolean);
  if (box.length !== 4) throw new Error(`${key}: malformed signature box`);
  const sigBytes = Buffer.from(box[1], "base64");
  if (sigBytes.length !== 74 || sigBytes.subarray(0, 2).toString("latin1") !== "ED") {
    throw new Error(`${key}: malformed signature`);
  }
  const keyId = sigBytes.subarray(2, 10);
  const sig = sigBytes.subarray(10);
  if (!keyId.equals(pubKeyId)) throw new Error(`${key}: key id mismatch`);
  const trusted = box[2].replace(/^trusted comment:\s*/, "");
  const globalSig = Buffer.from(box[3], "base64");
  if (!verify(null, digest, pub, sig)) throw new Error(`${key}: installer signature verification failed`);
  if (!verify(null, Buffer.concat([sig, Buffer.from(trusted)]), pub, globalSig)) {
    throw new Error(`${key}: trusted comment signature verification failed`);
  }
  const fields = Object.fromEntries(
    trusted.split("\t").map((part) => {
      const index = part.indexOf(":");
      return [part.slice(0, index), part.slice(index + 1)];
    }),
  );
  if (fields.version !== expectedVersion) throw new Error(`${key}: trusted version ${fields.version}`);
  if (fields.file !== expectedFile) throw new Error(`${key}: trusted file ${fields.file}`);
  if (!Number.isFinite(Number(fields.timestamp))) throw new Error(`${key}: bad timestamp`);
}
console.log(JSON.stringify({ ok: true, version: manifest.version, file: expectedFile, platforms: Object.keys(platforms) }));
'@
    Write-Utf8NoBom $verifyScript $verifyCode
    $verifyOutput = & node $verifyScript $latestPath $installerPath $publicKeyBase64 $version
    if ($LASTEXITCODE -ne 0) {
        Fail 'latest.json 独立验签失败'
    }
    Write-Host $verifyOutput
    $latestCheck = $verifyOutput | ConvertFrom-Json
}

# ---------------------------------------------------------------------------
# 校验和与报告
# ---------------------------------------------------------------------------
Write-Step '生成 SHA256SUMS 和本地发版报告'
$assetPaths = @($installerPath, $portablePath)
if (-not $Unsigned) { $assetPaths += $latestPath }
$assetNames = @($installerName, $portableName)
if (-not $Unsigned) { $assetNames += 'latest.json' }

$sumEntries = @()
$reportAssets = @()
for ($i = 0; $i -lt $assetPaths.Count; $i++) {
    $path = $assetPaths[$i]
    $name = $assetNames[$i]
    $sha = Get-FileSha256 $path
    $size = (Get-Item -LiteralPath $path).Length
    $sumEntries += [pscustomobject]@{ name = $name; line = "$sha  $name"; sha256 = $sha }
    $reportAssets += [pscustomobject]@{ name = $name; size = $size; sha256 = $sha }
}
$sumText = ((($sumEntries | Sort-Object name | ForEach-Object { $_.line }) -join "`n") + "`n")
Write-Utf8NoBom $sumsPath $sumText

$gitCommit = ''
if (Get-Command git -ErrorAction SilentlyContinue) {
    $gitCommit = (& git rev-parse --short HEAD 2>$null | Select-Object -First 1)
}
$wixInstalled = Test-Path -LiteralPath "${env:ProgramFiles(x86)}\WiX Toolset v3.14\bin\candle.exe"
$report = [ordered]@{
    product = 'Forge'
    version = $version
    generatedAt = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    gitCommit = $gitCommit
    rustHost = $rustHost
    signed = (-not $Unsigned)
    latestJsonVerified = [bool]$latestCheck
    updateKeySource = 'crates/winc-app/src/updates.rs FORGE_PUBLIC_KEY'
    assets = $reportAssets
    skipped = [ordered]@{
        msi = if (-not $wixInstalled) { 'WiX Toolset v3.14 not installed locally; generated by GitHub Actions' } else { $null }
        installerVerification = 'Not run locally to avoid modifying this machine registry/file associations; run release/windows/verify.ps1 on a clean test machine'
    }
}
Write-Utf8NoBom $reportPath (($report | ConvertTo-Json -Depth 6) + "`n")

Write-Step '本地发版完成'
Write-Host "版本：v$version"
Write-Host "安装包：$installerPath ($((Get-Item -LiteralPath $installerPath).Length) bytes)"
Write-Host "便携包：$portablePath ($((Get-Item -LiteralPath $portablePath).Length) bytes)"
if (-not $Unsigned) {
    Write-Host "更新清单：$latestPath（签名校验通过）"
}
Write-Host "校验和：$sumsPath"
Write-Host "报告：$reportPath"
if (-not $wixInstalled) {
    Write-Host '注意：本机未安装 WiX 3.14，未生成 MSI；GitHub Release 工作流会在 CI 中生成 MSI。' -ForegroundColor Yellow
}
Write-Host ''
Get-Content -LiteralPath $sumsPath