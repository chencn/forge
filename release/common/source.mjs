import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";
import { workspaceVersion } from "./version.mjs";

// Source inputs describe the run's commit; they must never select another ref
// whose code would execute with this run's cache and signing capabilities.
//
// Stable/beta releases build directly from `refs/heads/main` into a Draft Release whose
// `target_commitish` pins this immutable commit; GitHub creates the public `v<version>` tag
// atomically only when a maintainer publishes the draft. Tagged runs (`refs/tags/<tag>`, such as
// nightly) remain supported and must match the workflow tag ref.
function releaseSource({ env, sourceSha, releaseTag = env.RELEASE_TAG ?? "" }) {
  if ([env.GITHUB_SHA, sourceSha].some((sha) => !/^[0-9a-f]{40}$/.test(sha ?? ""))) throw new Error("workflow requires an immutable source commit");
  if (sourceSha !== env.GITHUB_SHA) throw new Error("checkout does not match the workflow commit");
  if (env.SOURCE_SHA !== undefined && env.SOURCE_SHA !== sourceSha) throw new Error("requested source does not match the workflow commit");
  const ref = env.GITHUB_REF ?? "";
  if (!ref.startsWith("refs/heads/") && !ref.startsWith("refs/tags/")) throw new Error("expected a branch or tag workflow ref");
  if (ref.startsWith("refs/tags/")) {
    const tag = ref.slice("refs/tags/".length);
    if (releaseTag && releaseTag !== tag) throw new Error("release tag does not match the workflow ref; dispatch the workflow on that tag");
    return { sha: sourceSha, releaseTag: tag };
  }
  if (ref === "refs/heads/main") {
    if (releaseTag) {
      const expected = `v${workspaceVersion()}`;
      if (releaseTag !== expected) throw new Error(`release tag ${releaseTag} does not match VERSION (${expected}) on main`);
      return { sha: sourceSha, releaseTag };
    }
    return { sha: sourceSha, releaseTag: "" };
  }
  if (releaseTag) throw new Error("release tag requires refs/heads/main or a matching refs/tags/<tag> workflow ref");
  return { sha: sourceSha, releaseTag: "" };
}

export function currentReleaseSource(env = process.env) {
  const sourceSha = execFileSync("git", ["rev-parse", "HEAD"], { encoding: "utf8" }).trim();
  return releaseSource({ env, sourceSha });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  currentReleaseSource();
}
