// Assemble all verified targets, write SHA256SUMS, upload once into one draft release, then publish it.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, createReadStream, existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

import { releaseAssets, releasePlatforms, requireFile } from "./collect-assets.mjs";
import { serverAsset, serverSystems } from "./servers.mjs";
import { workspaceVersion } from "./version.mjs";

// SHA256SUMS uses the GNU coreutils format (`sha256sum -c SHA256SUMS`; on Windows compare with
// `Get-FileHash <file> -Algorithm SHA256`).
const CHECKSUMS_FILE = "SHA256SUMS";

function hashFile(path) {
  return new Promise((resolve, reject) => {
    const hash = createHash("sha256");
    createReadStream(path)
      .on("error", reject)
      .on("data", (chunk) => hash.update(chunk))
      .on("end", () => resolve(hash.digest("hex")));
  });
}

/** `<hex>  <name>` lines sorted by name; the checksums file never lists itself. */
function formatChecksums(entries) {
  const lines = entries
    .filter(({ name }) => name !== CHECKSUMS_FILE)
    .map(({ name, sha256 }) => {
      if (!/^[0-9a-f]{64}$/.test(sha256)) {
        throw new Error(`${name}: not a SHA-256 digest`);
      }
      if (/[\r\n\\]/.test(name)) {
        throw new Error(`${name}: unsupported character in asset name`);
      }
      return { name, line: `${sha256}  ${name}` };
    })
    .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  return lines.map(({ line }) => `${line}\n`).join("");
}

// Every platform's files and every remote server must be present, and nothing else.
function releaseFiles({ version, tag, directory }) {
  if (tag !== `v${version}`) throw new Error(`Tag ${tag} does not match the VERSION file ${version}`);
  const files = [
    ...releasePlatforms.flatMap((platform) =>
      releaseAssets(platform, version).map((spec) => spec.name)),
    ...serverSystems.map((system) => serverAsset(version, system)),
  ];
  for (const name of files) requireFile(join(directory, name));
  const allowed = new Set([...files, CHECKSUMS_FILE]);
  for (const name of readdirSync(directory)) {
    if (!allowed.has(name)) throw new Error(`unexpected release asset: ${name}`);
  }
  return files.sort();
}

async function assembleRelease(options) {
  const files = releaseFiles(options);
  const entries = await Promise.all(files.map(async (name) => ({ name, sha256: await hashFile(join(options.directory, name)) })));
  writeFileSync(join(options.directory, CHECKSUMS_FILE), formatChecksums(entries));
  return [...files, CHECKSUMS_FILE];
}

// 把各平台构建时生成的更新条目并入同一个 latest.json。
function mergeUpdatePlatforms({ directory, metadataDirectory }) {
  const manifestPath = join(directory, "latest.json");
  const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
  manifest.platforms ??= {};
  for (const name of readdirSync(metadataDirectory).filter((file) => file.endsWith(".json")).sort()) {
    const fragment = JSON.parse(readFileSync(join(metadataDirectory, name), "utf8"));
    for (const [platform, entry] of Object.entries(fragment.platforms ?? {})) {
      if (platform in manifest.platforms && JSON.stringify(manifest.platforms[platform]) !== JSON.stringify(entry)) {
        throw new Error(`conflicting update entry for ${platform}`);
      }
      manifest.platforms[platform] = entry;
    }
  }
  writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
}

function existingDraft(releases, tag) {
  const matches = releases.filter((release) => release.tag_name === tag);
  if (matches.length > 1) throw new Error(`${tag} has multiple releases; remove the duplicate drafts before retrying`);
  if (matches[0] && !matches[0].draft) throw new Error(`${tag} is already published; refusing to replace its assets`);
  return matches[0];
}

function releaseNotes(version) {
  return `### ⏬ Download

| Platform | Download |
| --- | --- |
| Windows · x86_64 | \`Forge_${version}_x64-setup.exe\` |
| Windows · x86_64 · MSI | \`Forge-${version}-windows-x64.msi\` |
| Windows · x86_64 · Portable | \`Forge-${version}-windows-x64-portable.zip\` |
| macOS · Apple Silicon | \`Forge-${version}-macos-arm64.dmg\` |
| macOS · Intel | \`Forge-${version}-macos-x64.dmg\` |

Checksums are in \`SHA256SUMS\`. \`latest.json\` is the update manifest for Windows and existing macOS installations, the signed \`appcast-macos-*.xml\` feeds drive macOS in-app updates, and the \`winc-server-*\` files are the remote servers downloaded from the update channel for SSH hosts.
`;
}

async function main() {
  const args = process.argv.slice(2);
  const value = (flag) => args.includes(flag) ? args[args.indexOf(flag) + 1] : undefined;
  for (const flag of ["--tag", "--sha", "--dir"]) {
    if (!args.includes(flag) || !value(flag)) throw new Error(`missing ${flag}`);
  }
  const tag = value("--tag");
  const sha = value("--sha");
  if (!/^[0-9a-f]{40}$/.test(sha)) throw new Error("--sha must be an immutable Git commit");
  const repository = process.env.GH_REPO;
  const directory = value("--dir");
  const metadataDirectory = value("--metadata-dir");
  const version = workspaceVersion(process.cwd());
  if (metadataDirectory && existsSync(metadataDirectory)) {
    mergeUpdatePlatforms({ directory, metadataDirectory });
  }
  const files = await assembleRelease({ version, tag, directory });
  // A dry run exercises manifest/checksum generation without a GitHub write.
  if (args.includes("--dry-run")) {
    console.log(files.join("\n"));
    return;
  }
  const gh = (args, input) => execFileSync("gh", args, { encoding: "utf8", input, maxBuffer: 16 * 1024 * 1024 });
  // Resolve the actual tag, including annotated tags, never a same-named branch.
  const commit = JSON.parse(gh(["api", `repos/${repository}/commits/${encodeURIComponent(`refs/tags/${tag}`)}`]));
  if (commit.sha !== sha) throw new Error(`${tag} moved since the build started (${sha} -> ${commit.sha})`);
  const pages = JSON.parse(gh(["api", `repos/${repository}/releases?per_page=100`, "--paginate", "--slurp"]));
  let release = existingDraft(pages.flat(), tag);
  const unexpected = (release?.assets ?? []).filter(({ name }) => !files.includes(name));
  if (unexpected.length) {
    throw new Error(`draft contains assets outside this build; remove or reconcile them before retrying: ${unexpected.map(({ name }) => name).join(", ")}`);
  }
  if (!release) {
    // The tag already exists and was verified above. An explicit target_commitish
    // can require workflow-write permission, which GITHUB_TOKEN cannot grant.
    release = JSON.parse(gh(["api", "--method", "POST", `repos/${repository}/releases`, "--input", "-"], JSON.stringify({
      tag_name: tag, name: tag, draft: true,
      prerelease: version.includes("-"), body: releaseNotes(version),
    })));
  }
  gh(["release", "upload", tag, ...files.map((name) => join(directory, name)), "--repo", repository, "--clobber"]);
  // 所有文件上传完成后再发布，避免半成品 Release 对外可见。
  const prerelease = version.includes("-");
  release = JSON.parse(gh(["api", "--method", "PATCH", `repos/${repository}/releases/${release.id}`, "--input", "-"], JSON.stringify({
    draft: false,
    prerelease,
    make_latest: prerelease ? "false" : "true",
  })));
  console.log(`Release published: ${release.html_url}`);
  if (process.env.GITHUB_STEP_SUMMARY) {
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `Release published: ${release.html_url}\n\nBuilt from ${sha}; uploaded ${files.length} files.\n`);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
}
