// 为读取 latest.json 的 macOS / Linux 客户端生成安装包条目。
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { basename, dirname } from "node:path";
import { pathToFileURL } from "node:url";
import { loadSecretKey, signUpdateFile } from "./forge-latest.mjs";
import { workspaceVersion } from "./version.mjs";

const ARCH_KEYS = { arm64: "aarch64", x64: "x86_64" };

export function macosLatestPlatforms({
  file,
  arch,
  version,
  tag,
  repository = "chencn/forge",
  key = loadSecretKey(),
}) {
  const targetArch = ARCH_KEYS[arch];
  if (!targetArch) throw new Error(`unsupported architecture: ${arch}`);
  if (!existsSync(file) || !statSync(file).isFile() || !statSync(file).size) {
    throw new Error(`missing or empty macOS update archive: ${file}`);
  }
  const name = basename(file);
  const entry = {
    signature: signUpdateFile(readFileSync(file), name, version, key),
    url: `https://github.com/${repository}/releases/download/${tag}/${name}`,
  };
  return { platforms: { [`darwin-${targetArch}`]: entry, [`darwin-${targetArch}-app`]: entry } };
}

export function linuxLatestPlatforms({
  file,
  arch,
  version,
  tag,
  repository = "chencn/forge",
  key = loadSecretKey(),
}) {
  const targetArch = ARCH_KEYS[arch];
  if (!targetArch) throw new Error(`unsupported Linux architecture: ${arch}`);
  if (!existsSync(file) || !statSync(file).isFile() || !statSync(file).size) {
    throw new Error(`missing or empty Linux update archive: ${file}`);
  }
  const name = basename(file);
  const entry = {
    signature: signUpdateFile(readFileSync(file), name, version, key),
    url: `https://github.com/${repository}/releases/download/${tag}/${name}`,
  };
  return { platforms: { [`linux-${targetArch}-appimage`]: entry, [`linux-${targetArch}`]: entry } };
}

function main() {
  const args = process.argv.slice(2);
  const value = (flag) => args.includes(flag) ? args[args.indexOf(flag) + 1] : undefined;
  for (const flag of ["--file", "--arch", "--output"]) {
    if (!value(flag)) throw new Error(`missing ${flag}`);
  }
  const version = value("--version") ?? workspaceVersion();
  const platform = value("--platform") ?? "darwin";
  const generate = platform === "linux" ? linuxLatestPlatforms
    : platform === "darwin" ? macosLatestPlatforms
    : null;
  if (!generate) throw new Error(`unsupported platform: ${platform}`);
  const manifest = generate({
    file: value("--file"),
    arch: value("--arch"),
    version,
    tag: value("--tag") ?? `v${version}`,
    repository: value("--repository"),
  });
  const output = value("--output");
  mkdirSync(dirname(output), { recursive: true });
  writeFileSync(output, `${JSON.stringify(manifest, null, 2)}\n`);
  console.log(output);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}