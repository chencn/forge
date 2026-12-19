// Forge 2.x 沿用 Forge 1.x 的更新地址和更新模式：在 GitHub Release 里发布 Tauri 格式的
// latest.json，安装包用 minisign（Ed25519 + Blake2b-512 预哈希）签名，公钥仍是 tauri.conf.json
// 里钉死的那把（见 crates/winc-app/src/updates.rs 的 FORGE_PUBLIC_KEY）。
//
// 私钥读自 TAURI_SIGNING_PRIVATE_KEY（forge.key 文件的全部内容，或指向它的路径），有密码时读
// TAURI_SIGNING_PRIVATE_KEY_PASSWORD。用法：
//   node release/common/forge-latest.mjs --installer <Forge_x.y.z_x64-setup.exe> --output <latest.json>
// 可选 --version、--tag、--repository、--asset-name；默认取 VERSION 文件、v<version>、chencn/forge。
import { createHash, createPrivateKey, createPublicKey, sign, scryptSync, verify } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { pathToFileURL } from "node:url";

import { workspaceVersion } from "./version.mjs";

const KEY_FILE_LENGTH = 158;
const KEY_ID_OFFSET = 54;
const SECRET_KEY_OFFSET = 62;
const SECRET_KEY_BYTES = 64;
const SALT_OFFSET = 6;
const SALT_BYTES = 32;
const SCRYPT_OPS_OFFSET = 38;
const SCRYPT_MEM_OFFSET = 46;

// Forge 原版 tauri.conf.json 里钉死的更新公钥（与 crates/winc-app/src/updates.rs 的
// FORGE_PUBLIC_KEY / FORGE_KEY_ID 完全一致）。签名前必须核对，防止生产环境误用别的私钥
// （例如 Winc 的私钥或测试密钥）签出没人能通过验签的 latest.json。
const FORGE_KEY_ID = Buffer.from("a000a25817f308a4", "hex");
const FORGE_PUBLIC_KEY_RAW = Buffer.from(
  "f22b5c15ee77ce5661942434b27aea7990747af36624449e236053cbcc115bd8",
  "hex",
);

/// minisign 0.7.x 的 raw_scrypt_params：由私钥里记录的 opslimit / memlimit 推回 scrypt 参数。
function rawScryptParams(memlimit, opslimit) {
  const r = 8;
  const ops = Math.max(32768, opslimit);
  let nLog2 = 1;
  let p;
  if (ops < memlimit / 32) {
    p = 1;
    const maxn = ops / (r * 4);
    while (nLog2 < 63) {
      if (2 ** nLog2 > maxn / 2) break;
      nLog2 += 1;
    }
  } else {
    const maxn = memlimit / (r * 128);
    while (nLog2 < 63) {
      if (2 ** nLog2 > maxn / 2) break;
      nLog2 += 1;
    }
    const maxrp = Math.min(0x3fffffff, Math.floor(ops / 4 / 2 ** nLog2));
    p = Math.floor(maxrp / r);
  }
  if (nLog2 > 20) throw new Error("secret key scrypt parameters are too high");
  return { N: 2 ** nLog2, r, p };
}

/// 解析 Tauri 私钥（base64 的 minisign secret key box），返回 Ed25519 私钥和 8 字节 key id。
export function loadSecretKey(env = process.env) {
  const raw = (env.TAURI_SIGNING_PRIVATE_KEY ?? "").trim();
  if (!raw) throw new Error("TAURI_SIGNING_PRIVATE_KEY is not set");
  let text;
  if (existsSync(raw) && statSync(raw).isFile()) {
    text = readFileSync(raw, "utf8").trim();
  } else {
    text = raw;
  }
  // .key 文件里是整份 minisign secret key box 文本的 base64；也接受直接贴出 box 文本。
  if (!text.includes("untrusted comment:")) {
    text = Buffer.from(text, "base64").toString("utf8");
  }
  if (!text.includes("untrusted comment:")) throw new Error("invalid TAURI_SIGNING_PRIVATE_KEY");
  const encoded = text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .find((line) => line && !line.startsWith("untrusted comment:"));
  if (!encoded) throw new Error("invalid TAURI_SIGNING_PRIVATE_KEY");
  const bytes = Buffer.from(encoded, "base64");
  if (bytes.length !== KEY_FILE_LENGTH) throw new Error("invalid secret key length");
  if (!["Ed", "ED"].includes(bytes.subarray(0, 2).toString("latin1"))) {
    throw new Error("unsupported secret key algorithm");
  }
  if (bytes.subarray(4, 6).toString("latin1") !== "B2") {
    throw new Error("unsupported secret key checksum algorithm");
  }
  const keynum = Buffer.from(bytes.subarray(KEY_ID_OFFSET, KEY_ID_OFFSET + 8));
  const secret = Buffer.from(bytes.subarray(SECRET_KEY_OFFSET, SECRET_KEY_OFFSET + SECRET_KEY_BYTES));
  const opslimit = Number(bytes.readBigUInt64LE(SCRYPT_OPS_OFFSET));
  const memlimit = Number(bytes.readBigUInt64LE(SCRYPT_MEM_OFFSET));
  // 每次解密都用独立的副本，避免多次尝试（密码错误时回退无密码）把 keynum 重复异或。
  const decrypt = (passphrase) => {
    const { N, r, p } = rawScryptParams(memlimit, opslimit);
    const stream = scryptSync(
      Buffer.from(passphrase),
      bytes.subarray(SALT_OFFSET, SALT_OFFSET + SALT_BYTES),
      8 + SECRET_KEY_BYTES + 32,
      { N, r, p, maxmem: 256 * N * r + 1024 * 1024 },
    );
    const out = Buffer.from(secret);
    const unmaskedKeynum = Buffer.from(keynum);
    for (let i = 0; i < unmaskedKeynum.length; i += 1) unmaskedKeynum[i] ^= stream[i];
    for (let i = 0; i < out.length; i += 1) out[i] ^= stream[8 + i];
    return { keynum: unmaskedKeynum, privateKey: derive(out) };
  };
  const derive = (sk) => {
    const seed = sk.subarray(0, 32);
    const privateKey = createPrivateKey({
      key: Buffer.concat([Buffer.from("302e020100300506032b657004220420", "hex"), seed]),
      format: "der",
      type: "pkcs8",
    });
    const derived = createPublicKey(privateKey).export({ format: "der", type: "spki" }).subarray(-32);
    return derived.equals(sk.subarray(32, 64)) ? privateKey : null;
  };
  let privateKey = null;
  let resolvedKeynum = null;
  const password = env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? "";
  // 只含空白的密码（旧仓库 Secrets 里的占位值）按未设密码处理。
  const hasPassword = password.trim() !== "";
  if (hasPassword) {
    const result = decrypt(password);
    if (result.privateKey) {
      privateKey = result.privateKey;
      resolvedKeynum = result.keynum;
    }
  }
  if (!privateKey) {
    // 旧版 minisign 生成的私钥是明文；修正后的版本用空字符串加密；当密码 Secret 配错或
    // 留有占位值时，仍允许按无密码私钥校验，配错密钥本身会在下面的公钥核对处被拒绝。
    const raw = derive(secret);
    if (raw) {
      privateKey = raw;
      resolvedKeynum = Buffer.from(keynum);
    } else {
      const result = decrypt("");
      if (result.privateKey) {
        privateKey = result.privateKey;
        resolvedKeynum = result.keynum;
      }
    }
  }
  if (!privateKey || !resolvedKeynum) {
    throw new Error("cannot decrypt TAURI_SIGNING_PRIVATE_KEY: wrong password or corrupted key");
  }
  const publicRaw = createPublicKey(privateKey).export({ format: "der", type: "spki" }).subarray(-32);
  if (!resolvedKeynum.equals(FORGE_KEY_ID) || !publicRaw.equals(FORGE_PUBLIC_KEY_RAW)) {
    throw new Error(
      `TAURI_SIGNING_PRIVATE_KEY is not Forge's update key (got key id ${resolvedKeynum.toString("hex")}, expected ${FORGE_KEY_ID.toString("hex")})`,
    );
  }
  return { keynum: resolvedKeynum, privateKey };
}

/// 按 Tauri CLI 的格式签文件，返回 latest.json 的 signature 字段：整份 minisign 签名文本的 base64。
export function signUpdateFile(bytes, fileLabel, version, { keynum, privateKey }) {
  const prehash = createHash("blake2b512").update(bytes).digest();
  const signature = sign(null, prehash, privateKey);
  const signatureLine = Buffer.concat([Buffer.from("ED"), keynum, signature]).toString("base64");
  const trusted = `timestamp:${Math.floor(Date.now() / 1000)}\tfile:${fileLabel}\tversion:${version}`;
  const globalSignature = sign(null, Buffer.concat([signature, Buffer.from(trusted)]), privateKey);
  const publicKey = createPublicKey(privateKey);
  if (!verify(null, prehash, publicKey, signature)) throw new Error("update signature verification failed");
  if (!verify(null, Buffer.concat([signature, Buffer.from(trusted)]), publicKey, globalSignature)) {
    throw new Error("trusted comment signature verification failed");
  }
  const box = `untrusted comment: signature from tauri secret key\n${signatureLine}\ntrusted comment: ${trusted}\n${globalSignature.toString("base64")}\n`;
  return Buffer.from(box).toString("base64");
}

export function latestJson({ installer, version, tag, repository, assetName, key = loadSecretKey() }) {
  const bytes = readFileSync(installer);
  const signature = signUpdateFile(bytes, basename(installer), version, key);
  const url = `https://github.com/${repository}/releases/download/${tag}/${assetName ?? basename(installer)}`;
  const entry = { signature, url };
  return {
    version,
    pub_date: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
    // Forge 1.x 的 Tauri 更新器按版本安装方式取名（NSIS）；同时给出通用键以兼容不同插件版本。
    platforms: { "windows-x86_64-nsis": entry, "windows-x86_64": entry },
  };
}

function main() {
  const args = process.argv.slice(2);
  const value = (flag) => args.includes(flag) ? args[args.indexOf(flag) + 1] : undefined;
  const installer = value("--installer");
  if (!installer) throw new Error("--installer is required");
  const version = value("--version") ?? workspaceVersion();
  const manifest = latestJson({
    installer,
    version,
    tag: value("--tag") ?? `v${version}`,
    repository: value("--repository") ?? "chencn/forge",
    assetName: value("--asset-name"),
  });
  const output = value("--output") ?? join(dirname(installer), "..", "updates", "latest.json");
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