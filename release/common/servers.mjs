// The remote servers: Winc uploads one of them to an SSH host. They are not inside the packages;
// each build records them in WINC_REMOTE_SERVERS (system, size and SHA-256), and the app downloads
// the one a host needs from the update channel, as `winc-server-<version>-<system>`.
//
//   node release/common/servers.mjs manifest --dir target/remote-server
//     Prints WINC_REMOTE_SERVERS=... and, on GitHub Actions, adds it to the job's environment, so
//     the build that follows records the servers.
//   node release/common/servers.mjs stage --dir target/remote-server --out <release assets>
//     Copies the servers under their release file names.
import { createHash } from "node:crypto";
import { appendFileSync, copyFileSync, existsSync, mkdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { version as currentVersion } from "./config.mjs";
import { requireFile } from "./collect-assets.mjs";

// Must match the programs `cargo xtask server` builds (xtask/src/server.rs).
export const serverSystems = [
  "Linux-x86_64", "Linux-aarch64", "Darwin-arm64", "Darwin-x86_64",
  "Windows-x86_64", "Windows-aarch64",
];

export const serverAsset = (version, system) => `winc-server-${version}-${system}`;

function built(dir, system) {
  const file = join(dir, `winc-server-${system}`);
  requireFile(file);
  return file;
}

function manifest(dir) {
  return serverSystems.map((system) => {
    const content = readFileSync(built(dir, system));
    return `${system}:${content.length}:${createHash("sha256").update(content).digest("hex")}`;
  }).join(" ");
}

function stage(dir, out, version) {
  mkdirSync(out, { recursive: true });
  return serverSystems.map((system) => {
    const to = join(out, serverAsset(version, system));
    if (existsSync(to)) throw new Error(`release asset already staged: ${to}`);
    copyFileSync(built(dir, system), to);
    return to;
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const [command, ...args] = process.argv.slice(2);
    const value = (flag) => args.includes(flag) ? args[args.indexOf(flag) + 1] : undefined;
    if (!value("--dir")) throw new Error("missing --dir");
    if (command === "manifest") {
      const line = `WINC_REMOTE_SERVERS=${manifest(value("--dir"))}`;
      console.log(line);
      if (process.env.GITHUB_ENV) appendFileSync(process.env.GITHUB_ENV, `${line}\n`);
    } else if (command === "stage") {
      if (!value("--out")) throw new Error("missing --out");
      console.log(stage(value("--dir"), value("--out"), currentVersion()).join("\n"));
    } else {
      throw new Error("usage: servers.mjs manifest|stage --dir <servers> [--out <assets>]");
    }
  } catch (error) { console.error(error.message); process.exitCode = 1; }
}
