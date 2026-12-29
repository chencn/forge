# Releasing winc

Every merge into `main` starts the Release workflow on `refs/heads/main`, builds six native
targets, and assembles one **draft** GitHub Release whose `target_commitish` pins that commit. No
public `v<version>` Git tag is pushed ahead of time: GitHub creates the tag atomically only when a
maintainer reviews and publishes the draft. No platform job uploads directly to a Release.

Raise the version on `dev` before opening the pull request into `main`: its "Release version" check
fails while the version is already tagged, and a push to `main` with such a version fails instead
of releasing it again. To retry a failed build, rerun the Release workflow on `main` (or use
"Re-run failed jobs" / `Release · Finalize` if only macOS signing failed).

## Layout

| Path | Contents |
| --- | --- |
| `.github/workflows/release-tag.yml` | Checks `VERSION` on each merge into `main` and dispatches the Release workflow on `main` |
| `.github/workflows/nightly.yml` | Daily automated nightly tag from `dev` (04:00 UTC+8) when new commits exist |
| `.github/workflows/release.yml` | Entry point: prepare, the six platform builds, and the draft (or nightly prerelease) |
| `.github/workflows/release-finalize.yml` | Verifies locally signed macOS DMGs from a draft release, signs appcasts, and merges assets from a prior Release run |
| `.github/workflows/release-arch-repo.yml` | Stages the signed Arch repository after a stable release is published |
| `.github/workflows/release-{prepare,macos,linux,windows}.yml` | Reusable jobs called by `release.yml` |
| `.github/actions/build-setup/` | Shared source check and toolchain setup; pins the release Rust version |
| `release/macos/` | `package.sh` (app, dmg, appcast), `verify.sh`, and Apple signing setup |
| `release/linux/` | `package.sh` (AppImage and deb), the glibc baseline (`baseline.*`), pinned packaging tools, desktop entry and AppRun |
| `release/linux/arch/` | Arch package recipe, repository staging and installer template |
| `release/windows/` | `package.ps1` (NSIS, MSI, portable zip), `sign.ps1`, `signpath.ps1`, `verify.ps1`, installer templates |
| `release/common/` | Shared by all platforms: version, build config, update signing, remote servers, asset staging, publication |

## Version and source

The release version is the single line of the `VERSION` file at the repository root. To prepare a
version, edit that file, commit it, then merge into `main`. The program reads the same file at
compile time through the `winc-version` crate.

The crates themselves carry no version: Cargo hashes a package's version into its build
artifacts, so a version in `Cargo.toml` would rebuild every crate from scratch on each release and
leave the old artifacts in `target`. `Cargo.lock` therefore does not change with the release
version. The Release workflow rejects a `Cargo.lock` that does not match `Cargo.toml`, a tag that
does not equal `v<version>`, a checkout that differs from the workflow's immutable commit, or a
tag that moved after the build began.

The Release workflow can also be dispatched manually. With `release_tag` set, a branch-context request
dispatches a new run on that existing tag. With no tag selected, a branch run builds downloadable
Actions artifacts (and can select a single platform via `targets`) without creating a Release. The
builds sign the update feed, so a branch run needs that branch added to the `release` environment's
deployment branches first. An existing version tag is not recreated; rerun the Release workflow on
that tag to retry a failed build.

Nightly builds run from `.github/workflows/nightly.yml` against a separate `nightly` environment
(deployment tag rule `v*-nightly.*`, no manual reviewer gate, and a dedicated
`WINC_UPDATE_PRIVATE_KEY` secret). Windows nightly builds default to unsigned (`windows_signing=none`)
to preserve SignPath quota, publish directly as GitHub prereleases (`make_latest=false`), and prune
older nightly releases and tags beyond the newest 14.

## Signing configuration

Apart from the update key, names are identical to DEEIX Chat. Store private values as **Secrets**
of the `release` environment (**Settings → Environments → release**), not as repository Secrets,
Variables or committed files. The environment admits only the protected `main` branch and `v*` tags
(for `release-arch-repo.yml` on release publication) and needs a maintainer's approval, so a
workflow changed on another branch cannot read the keys. Each release run waits for that approval
before the platform builds start, and the Arch repository run waits again.

| Secrets | Purpose |
| --- | --- |
| `WINC_UPDATE_PRIVATE_KEY` | Required: contents of a current Sparkle exported key file, base64 encoding a 32-byte Ed25519 seed |
| `SIGN_AND_NOTARIZE_SCRIPT_URL`, `SIGN_AND_NOTARIZE_BASE_URL`, `SIGN_AND_NOTARIZE_API_TOKEN`, `SIGN_AND_NOTARIZE_HELPER_URL` | Optional external Apple signing provider; configure all four together |
| `SIGN_AND_NOTARIZE_HTTP_PROXY`, `SIGN_AND_NOTARIZE_HTTPS_PROXY` | Optional proxy URLs for downloading and running the external Apple signing script for both the app and DMG. Set either or both to override `HTTP_PROXY` and `HTTPS_PROXY` respectively, including their lowercase equivalents. |
| `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_ID`, `APPLE_PASSWORD` | Optional local Apple Developer ID provider; certificate is a base64-encoded P12 |
| `SIGNPATH_API_TOKEN` | Optional Windows Authenticode provider via [SignPath](https://signpath.io); pair with `release` environment Variables `SIGNPATH_ORGANIZATION_ID`, `SIGNPATH_PROJECT_SLUG`, and optional `SIGNPATH_SIGNING_POLICY` (defaults to `release-signing`) |
| `WINDOWS_CERTIFICATE`, `WINDOWS_CERTIFICATE_PASSWORD` | Optional local Windows Authenticode provider; certificate is a base64-encoded PFX |

The four external signing Secrets already configured for Winc retain their original names and
meaning. A complete external provider takes priority over local Apple credentials, and a complete
SignPath configuration takes priority over a local Windows PFX certificate (signing `winc.exe` and
`winc-pty.exe` via the `winc-binaries` artifact configuration before packaging, then signing the
NSIS and MSI installers via `winc-installers`). Partial provider configuration fails; with no Apple
provider, packages are ad-hoc signed. Without a Windows signing provider, installers are unsigned.
Updater signatures remain mandatory on every platform.

`WINC_UPDATE_PRIVATE_KEY` is a **Sparkle seed** that signs every update package and appcast. Store
it in the `release` environment; it is never shared with other projects. With the pinned Sparkle
tools, generate a dedicated Winc key and export it using
`generate_keys --account com.deeix.winc`, followed by
`generate_keys --account com.deeix.winc -x <private-key-file>`. Use the exported file's contents as
the Secret; do not commit it. Older 96-byte Sparkle exports are rejected.
Keep this key across releases: an installed application trusts the public key embedded in its build.

The build derives `WINC_UPDATE_PUBLIC_KEY` from that seed and `WINC_UPDATE_CHANNELS` from the
version (see below). Neither needs a repository Variable.

## Artifacts and updates

| Platform | Release filenames, prefixed with `Winc-<version>-` |
| --- | --- |
| macOS Apple silicon | `macos-arm64.dmg` |
| Linux x86_64 | `linux-x64.AppImage`, `linux-x64.deb`, `linux-x64.rpm` |
| Linux ARM64 | `linux-arm64.AppImage`, `linux-arm64.deb`, `linux-arm64.rpm` |
| Windows x86_64 | `windows-x64-setup.exe`, `windows-x64.msi`, `windows-x64-portable.zip` |
| Windows ARM64 | `windows-arm64-setup.exe`, `windows-arm64.msi`, `windows-arm64-portable.zip` |

All packages include the terminal helper. macOS and Linux packages do not include the remote
servers, the programs Winc uploads to an SSH host; Windows packages bundle only the
matching-architecture Linux server (`winc-server-Linux-x86_64` or `winc-server-Linux-aarch64`)
so WSL workspaces work offline. The **Remote servers** jobs build them once for every host system, each
build records their sizes and SHA-256 (`WINC_REMOTE_SERVERS`, from `release/common/servers.mjs`),
and they become six release assets of their own, `winc-server-<version>-<system>`
(`Linux-x86_64`, `Linux-aarch64`, `Darwin-arm64`, `Darwin-x86_64`, `Windows-x86_64`,
`Windows-aarch64`). When a host lacks the current server, the app looks for it in its install
location (or `WINC_SERVER_DIR`, for a distribution that packages the servers itself), then in its
cache, and otherwise downloads that one from the update channel and checks it against the record.
macOS containers use the same final app and retain the
macOS 11 minimum. Linux programs are compiled in a manylinux_2_28 image (`release/linux/baseline.sh`),
so they need glibc 2.28 or newer whatever the runner has; `verify-baseline.sh` fails the build when
a program needs a newer one, and the deb declares the same version. Each architecture is compiled
and packaged on a runner of its own kind. The rpm wraps the same binaries in a Fedora container:
rpmbuild derives the glibc requirement, and the window system libraries loaded at run time are
required by soname, so it installs on Fedora 40 or newer, RHEL 8 or newer and openSUSE Tumbleweed;
it is installed into AlmaLinux 8, which has glibc 2.28, as part of the build. Debian and RPM
prerelease versions use `~` so the final release sorts after its betas.
Stable `X.Y.Z` releases also include `winc-<version>-1-x86_64.pkg.tar.zst` and
`winc-<version>-1-aarch64.pkg.tar.zst`, each built from the Linux binaries of its architecture.
Arch Linux ARM has no official container image, so the aarch64 package is built and verified in
one imported from its root filesystem, whose signature is checked against the fingerprint of its
build system key. The Arch packages use pacman for updates.

Each release also has five signed appcasts for the in-app updater: `appcast-macos-arm64.xml`, `appcast-linux.xml` (x86_64), `appcast-linux-arm64.xml`,
`appcast-windows.xml` (x86_64), and `appcast-windows-arm64.xml`. They list the dmg, the
AppImage, and the NSIS and MSI installers, each with its EdDSA signature; the deb, the rpm and the
portable zip are downloads only. Installs that cannot update themselves (deb, rpm, the Arch
package, the portable zip) still read their platform's appcast and only notify: the update button
opens the downloads page, or suggests `pacman -Syu` for the Arch package. `SHA256SUMS` covers the assets assembled before publication.

### Windows package managers

Both read the published GitHub Release; neither is built here.

- **winget** (`DEEIX-AI.Winc`): the manifest lives in microsoft/winget-pkgs; this repository does
  not submit new versions to it. The installers update themselves, so winget only sees the newer
  version.
- **Scoop** (`winc`, in the Extras bucket): the manifest lives in ScoopInstaller/Extras and its bot
  follows new releases. It depends on these names staying as they are: the tag `v<version>`, the
  asset `Winc-<version>-windows-x64-portable.zip`, `SHA256SUMS`, and `winc.exe`, `bin\winc.cmd` and
  the `data` folder inside the zip. Scoop keeps `data` across versions. A Scoop install does not
  update itself: it finds Scoop's record beside `winc.exe` and tells the user to run
  `scoop update winc`.

### Update channel (winc.si)

The workflows only produce these files; winc.si deploys them and serves the update channel. The
contract between the two:

| Version | Channel URL built into the app |
| --- | --- |
| Release, such as `1.2.0` | `https://winc.si/releases` |
| Beta prerelease, such as `1.2.0-beta.1` | `https://winc.si/releases/beta` |
| Nightly prerelease, such as `1.2.0-nightly.1` | `https://winc.si/releases/nightly` |

The app reads `<channel URL>/appcast-<platform>.xml`, and each appcast's download URLs are
`<channel URL>/<file name>`. To ship a version, deploy its appcasts and the files they list to that
URL, together with its six `winc-server-<version>-<system>` files. Keep the servers of every
released version there: an installed version downloads its own servers whenever it meets a new
kind of host, and cannot connect to one without them. Appcasts are signed, so winc.si must serve
them unchanged. The channel URL is defined once, in `channelBase` in `release/common/config.mjs`.

The in-app release notes are not part of a channel. The app reads
`https://winc.si/releases/notes/<language>.md` (`en.md`, `zh-cn.md`) when the user opens them;
winc.si generates these files from its changelog. Each release starts with a `## <version> · <date>`
line, which the app uses to pick the releases to show (`crates/winc-app/src/release_notes.rs`).

Windows NSIS installations are per-user; MSI installations are per-machine and use the fixed
Forge UpgradeCode `99BA840A-A1F7-4A8C-A87E-963A843D5517`. Do not change it between releases. Each installer
writes `winc-installation` beside the executable. The updater selects the matching NSIS/MSI
enclosure, verifies its signature, waits for the app to exit, installs silently, and restarts only
when requested. MSI updates request elevation when required. Portable Windows and deb installations
continue to use manual or package-manager updates.

### Arch repository (winc.si)

The **Release · Sign Arch repository** workflow stages `deeix-ai-winc` after a stable GitHub
Release is published. Add the following secrets to the `release` environment.

| Name | Value |
| --- | --- |
| `WINC_ARCH_SIGNING_PRIVATE_KEY` | Passphrase-protected OpenPGP signing key exported with `gpg --armor --export-secret-keys <fingerprint>` |
| `WINC_ARCH_SIGNING_PASSPHRASE` | Passphrase for the Arch signing key |
| `WINC_ARCH_SIGNING_FINGERPRINT` | Full 40-digit uppercase fingerprint without spaces |

After signing succeeds, download `winc-arch-repo-<tag>.zip` from the release's Assets and deploy its
contents under `https://winc.si/releases/arch/`. Deploy releases in version order. Upload the
versioned package and its signature before publishing the indexes and matching signatures together.
Use the generated installer and publish the full fingerprint on the download page after verifying
the first deployment.

For local signing, set the same fingerprint and run `bash release/linux/arch/prepare-repo.sh --tag
v1.2.3 --out target/winc-arch-v1.2.3` on an Arch machine with the signing key and an authenticated `gh`.

On x86_64 Arch Linux, aarch64 Arch Linux ARM or an Arch-based distribution (CachyOS, EndeavourOS,
Omarchy and others that set `ID_LIKE=arch` or ship `/etc/arch-release`), download and run the
installer to configure the signed repository and install Winc. The installer places the repository
ahead of the others in `/etc/pacman.conf`, because pacman takes a package from the first repository
that has it and Arch's `extra` repository also ships winc; running it again moves an existing entry
there. It then runs a full system upgrade and prompts for confirmation.

```bash
curl --proto '=https' --tlsv1.2 -fL -o install-arch.sh \
  https://winc.si/releases/arch/install-arch.sh
sudo bash ./install-arch.sh
```

Once the repository is configured, install with `sudo pacman -Syu winc` and update with
`sudo pacman -Syu`.

## Verification and publication

Before uploading, macOS checks both container contents, architectures, minimum system versions,
signatures and notarization where configured. Linux checks the newest glibc symbol the programs
need, the AppImage for bundled Wayland libraries, inspects the deb, installs the rpm in clean
containers, and installs the stable Arch packages in clean containers. Windows checks
signatures and exercises NSIS/MSI installation and the update launcher using paths containing spaces.

The single publication job requires all six verified target artifacts. It refuses missing,
duplicate or unexpected assets, multiple drafts for the tag, and replacing an already published
Release. Retrying a draft replaces the same expected asset names. Publishing remains a manual
action after reviewing the draft, release notes and checksums.
