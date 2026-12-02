# Releasing Reißbrett

Every push to the `release` branch runs `.github/workflows/release.yml`. The workflow builds
installers for macOS, Windows, Linux and the web, plus a FreeBSD tarball and the collaboration
server for Linux, then creates or updates a **draft** GitHub Release named `Reißbrett v<version>`.
Nobody sees a draft until a maintainer publishes it.

This is Reißbrett's copy of the shared [release playbook](release-playbook.md) (PhotoCraft is the
reference implementation). User-facing names say **Reißbrett**. Files, binaries and ids stay
lowercase (`reissbrett-<version>-<platform>-<arch>.<ext>`, `de.glennski.reissbrett`).

## Reißbrett's names

| Thing | Value |
|---|---|
| Display name | Reißbrett |
| Packages / binaries | `reissbrett` (app), `reissbrett-cli` (headless CLI), `reissbrett-web` (browser) |
| Bundle / app id | `de.glennski.reissbrett` (CLI signing identifier `de.glennski.reissbrett-cli`) |
| Native document | `.figcraft`, MIME `application/x-reissbrett`, UTI `de.glennski.reissbrett.document` |
| Also opens | `.svg`, `.png`, `.jpg`/`.jpeg` ("Open with", never the default app) |
| WiX UpgradeCode | `7F8B9827-D065-41B7-A514-2A454B21F484` (fixed forever; never reuse it in another app) |
| Linux categories | `Graphics;2DGraphics;VectorGraphics;X-Design;` (`Design` isn't a registered freedesktop category, so `desktop-file-validate` rejects it) |

## Cutting a release

1. **Bump the version** on `main`. It lives only in `[workspace.package] version` in the root
   `Cargo.toml`:

   ```sh
   cargo run -p xtask -- version              # prints the current version, e.g. 0.1.0
   cargo run -p xtask -- version set 0.2.0    # or 0.2.0-rc.1; updates Cargo.toml and Cargo.lock
   ```

   (`cargo xtask …` is the same once `.cargo/config.toml` has the `xtask = "run -p xtask --"`
   alias.) Commit `Cargo.toml` + `Cargo.lock`.
2. **Fast-forward `release` to `main`** and push (release managers only; the ruleset enforces it).
   The workflow starts by itself.
3. **Wait for the draft** (`Reißbrett v0.2.0`, tagged `v0.2.0` on the pushed commit) with every
   artifact and `SHA256SUMS.txt`. Notes are generated from the merged PRs.
4. **Check it.** Any `::warning::` in the job summaries means a signing secret was missing and
   that artifact is unsigned: fix the secret and re-run, don't publish.
5. **Publish** the draft. Versions with a pre-release suffix (`-rc.1`) are marked pre-release.

Pushing to `release` again before publishing rebuilds the same draft and replaces its assets.
After the draft is published, the workflow refuses to touch that version again, so bump first.

**Dry runs:** `gh workflow run release.yml --ref <branch> -f version=0.2.0-rc.1` builds every
unsigned platform (Linux, Flatpak, FreeBSD, Web, the server) on any branch. Only the macOS,
Windows and draft-release jobs declare `environment: release`; off the `release` branch the
environment refuses them (0 steps) and no release is created. The `version` input is applied with
`xtask version set` before building, so the binaries report it too. The two Docker jobs
(`server-docker-files`, `server-image`) run only for a real run on the `release` branch, never for
the nightly dry run or another branch, so a dry run pushes no image.

## The default server

Share ▸ Online uses the server in Preferences, which starts as the public one built into the app
(`reissbrett_engine::live::DEFAULT_SERVER`). Distributions that would rather not ship that default
set `REISSBRETT_DEFAULT_SERVER` when building: to their own server's address (`wss://host/`), or to
nothing for a build with no default, where online sharing stays off until the user enters a
server (sharing on the local network works either way):

```sh
REISSBRETT_DEFAULT_SERVER= cargo build --release -p reissbrett          # no default server
REISSBRETT_DEFAULT_SERVER=wss://design.example.org/ cargo build --release -p reissbrett
```

The release workflow leaves it unset. The public server's terms are in
[`online-sharing-terms.md`](online-sharing-terms.md).

## The default font

New text starts in Inter (`reissbrett_doc::DEFAULT_FONT`). A distribution whose users mostly write a
script Inter lacks (Thai, say) can name another family with `REISSBRETT_DEFAULT_FONT` when building;
unset or empty means Inter. Pick a family the build embeds from craft-fonts (the web build has no
other fonts) or one its users have installed:

```sh
REISSBRETT_DEFAULT_FONT="Noto Sans Thai" cargo build --release -p reissbrett
```

Files record each text's family, so the variable only changes what new text starts in: a file
saved by one build keeps its fonts in a build with another default. Like any other family, it
renders only where it is available (embedded or installed); elsewhere the text falls back to the
faces that are. The release workflow leaves it unset.

## What gets built

| Platform | Artifacts | Built on |
|---|---|---|
| macOS 11+ (universal) | `reissbrett-<v>-macos-universal.dmg`, `reissbrett-cli-<v>-macos-universal.zip` | `macos-15-xlarge` |
| Windows 10+ x64 / x86 / arm64 | `reissbrett-<v>-windows-<arch>.msi`, `reissbrett-<v>-windows-<arch>-portable.zip` | `windows-latest` (arm64 cross-compiled) |
| Linux x86_64 / aarch64 | `reissbrett-<v>-linux-<arch>.{AppImage,AppImage.zsync,deb,rpm,tar.gz,flatpak}` | `ubuntu-22.04` / `ubuntu-22.04-arm` (Flatpak: 24.04) |
| Linux riscv64 | `reissbrett-<v>-linux-riscv64.tar.gz` (CLI smoke-tested under QEMU; needs glibc ≥ 2.39) | cross-compiled on `ubuntu-24.04` against ports.ubuntu.com riscv64 libraries |
| FreeBSD 14 x86_64 | `reissbrett-<v>-freebsd-x86_64.tar.gz` | FreeBSD 14.3 VM on `ubuntu-latest` |
| Web | `reissbrett-web-<v>.zip` (static site; [`packaging/web/README.md`](../packaging/web/README.md)) | `ubuntu-latest` |
| Server, Linux x86_64 / aarch64 | `reissbrett-server-<v>-linux-<arch>.tar.gz` (the collaboration server; [`server.md`](server.md)) | `ubuntu-22.04` / `ubuntu-22.04-arm` |
| Server, Docker | `reissbrett-server-<v>-docker.zip`, `docker-compose.yml`, and the image `ghcr.io/<owner>/reissbrett-server:<v>` for amd64 and arm64 ([Server release assets](#server-release-assets)) | `ubuntu-24.04` (release branch only) |

`reissbrett-cli` ships in every desktop package (and its own macOS zip) when `apps/reissbrett-cli`
is in the workspace: `packaging/env.sh` sets `BINS`/`HAS_CLI` from that, and `package.ps1`,
`reissbrett.wxs` (`HasCli`), `nfpm.yaml` (`#cli` lines) and the Flatpak bundle follow it.

`reissbrett --version` prints the version and, in CI builds, the commit (`REISSBRETT_BUILD_SHA`,
read by `apps/reissbrett/build.rs`).

**The collaboration server** (`apps/reissbrett-server`, binary `reissbrett-server`, see
[`server.md`](server.md)) is built by the `server` job with `packaging/server/package.sh`: a
headless binary, so not part of `BINS` (which every desktop package installs) and no installer,
desktop file or fonts. Its archive holds the binary, the licences, `server.md` and the deployment
examples from `packaging/server/` (systemd unit, Caddyfile, nginx; the Dockerfile builds from
the sources). Linux only for now; elsewhere operators build it with
`cargo build --release -p reissbrett-server`.

**Fonts.** Every build job, the web one included (`web-craft-fonts`), checks out
[craft-fonts](https://github.com/storytold/craft-fonts) at `craft-fonts-ref` (in `release.yml`) and
builds with `CRAFT_FONTS_DIR` and `CRAFT_FONTS_REQUIRED=1`, so releases embed its fonts and fail
rather than ship without them. The browser has no system fonts, so a web build without craft-fonts
can't draw text.
`crates/text/build.rs` reads both `fonts/manifest.txt` and `fonts/latin-manifest.txt`, so the pin
must combine the Latin presentation catalog and the current core UI faces. Required web builds
validate the emitted Inter Regular/SemiBold and Noto Sans Georgian Regular faces after filtering;
a missing required face, style or asset fails the required web build. Excluded Adobe rows
are skipped before resolving their asset paths.
Native builds retain the permitted Latin presentation faces. Source Sans 3 and Source Serif 4
are filtered on every target under Reißbrett's asset policy. The web build keeps its smaller
allowlist: Inter, Noto Sans Georgian and Archivo SemiBold when supplied. A distribution whose
users write another script adds the manifest families it needs, comma-separated, with
`REISSBRETT_WEB_FONTS` (`REISSBRETT_WEB_FONTS="Noto Sans Thai" trunk build --release`); a named family
the build doesn't embed gets a warning, and each one adds its size to the wasm, which must stay
under the size gate in `packaging/web/package.sh`. Packages carry each embedded font's licence as `OFL-<family>.txt`
(`copy_font_licences` in `packaging/env.sh`; `Contents/Resources/Licenses` in the macOS app).

### macOS

`packaging/macos/package.sh [--arch universal|aarch64|x86_64]` builds both Apple targets with
`MACOSX_DEPLOYMENT_TARGET=11.0`, joins them with `lipo` and assembles `Reissbrett.app`
(`Contents/MacOS/Reißbrett`, `Contents/Resources/Reißbrett.icns`, `Info.plist` from
`Info.plist.in`). The `.icns` is generated at packaging time with `iconutil` from the committed
`assets/app-icon/reissbrett-<size>.png` (made by `cargo xtask icon`); it is never committed.
Signing goes inside-out with the hardened runtime and a timestamp (empty entitlements), then the
app is notarized and stapled, put on a DMG with an `Applications` link (`hdiutil create -fs HFS+`,
with retries for transient device contention), and the DMG is signed, notarized and stapled.
The CLI is signed with the same identity and notarized as a zip. `packaging/macos/verify.sh` checks the artifacts as shipped
(signature integrity is always required; Developer ID and notarization checks require secrets).
Both scripts mount the finished DMG read-only, verify `Reissbrett.app` with `codesign --verify
--deep --strict`, copy it out with `ditto`, and repeat the check. Notarized builds also validate
the app's stapled ticket and Gatekeeper acceptance in both locations. The image is detached on
success or failure; neither check repairs metadata. `makehybrid -hfs` is avoided because it adds
FinderInfo to resources after signing (#387). `bash packaging/macos/dmg-test.sh` exercises this
round trip with an ad-hoc signed fixture, rejects FinderInfo in either the image or installation
copy, a missing app and a top-level app symlink, and checks mount cleanup. The release workflow runs it once
in a separate `macOS DMG integrity` job, without signing secrets, before the shared release job.
Local packaging runs only the real artifact checks, without repeating the fixture test.

Locally (no certificates: ad-hoc signature, no notarization):

```sh
packaging/macos/package.sh --arch aarch64     # quick, host-only; omit --arch for universal
packaging/macos/verify.sh --arch aarch64
hdiutil attach -nobrowse -readonly dist/release/reissbrett-*-macos-aarch64.dmg   # inspect, then detach
```

#### Building on a Mac

The official macOS artifacts are built by the release workflow on the GitHub macOS runner
(`macos-15-xlarge`, `macos-15` in a fork without larger runners), signed and notarized with the
`release` environment's secrets. A Mac is only needed for a local test build, or to sign locally.
macOS cannot be built on Windows or in Docker. `packaging/macos/local-build.sh` wraps the two
scripts above for that:

```sh
packaging/macos/local-build.sh --check-only   # lists missing tools and how to install them; installs nothing
packaging/macos/local-build.sh                # this Mac's architecture, ad-hoc signed
packaging/macos/local-build.sh --universal    # both architectures, as released
packaging/macos/local-build.sh --server-image # also a reissbrett-server:local image for this Mac's architecture
packaging/macos/local-build.sh --web          # also the browser client (needs trunk)
```

It builds, runs `verify.sh`, and prints where the `.dmg` is and how to open it. An ad-hoc build runs
on that Mac only; Gatekeeper rejects it elsewhere. To sign locally, export `MACOS_SIGN_IDENTITY` (a
Developer ID Application identity in your keychain) before running it, and `APPLE_ID`,
`APPLE_PASSWORD` (an app-specific password) and `APPLE_TEAM_ID` as well to notarize. Signing and
notarization need Apple's tools and your Apple credentials; keep them in your shell or keychain,
never in the repository.

### Windows

`packaging/windows/package.ps1 -Arch x64|x86|arm64` builds with `+crt-static` (no VC++
redistributable), checks each exe's PE machine and subsystem (app GUI, CLI console), signs the
exes, builds the MSI with WiX v5 (`reissbrett.wxs`: per-user by default, "Everyone" optional, Start Menu shortcut, owner of
`.figcraft`, "Open with" for SVG/PNG/JPEG, App Paths, setup wizard with art drawn from the app
icon), validates ICE50, signs the MSI and zips a portable build. `sign.ps1` uses a `.pfx`
(`WINDOWS_CERTIFICATE*`) or Azure Trusted Signing (`AZURE_*`), else warns and leaves files
unsigned. `apps/reissbrett/build.rs` embeds the icon and version info with `winresource`.
`.github/workflows/windows-arm64.yml` installs the arm64 MSI on real ARM64 hardware nightly.

Locally on Windows: `dotnet tool install -g wix --version 5.0.2`,
`wix extension add -g WixToolset.UI.wixext/5.0.2 WixToolset.Util.wixext/5.0.2`, then
`pwsh packaging/windows/package.ps1 -Arch x64`.

**Upgrading in place.** Running a newer MSI over an installed Reißbrett updates it: the
`UpgradeCode` is fixed (see the table above), `MajorUpgrade` replaces the old product (also for
pre-releases of one `X.Y.Z`, `AllowSameVersionUpgrades`) and refuses a downgrade, and the new
copy goes to the folder the old one used, in the same context (only for me, or everyone; a copy
installed the other way is refused, with a message, not duplicated). File associations, the Start
menu shortcut and the uninstall entry are replaced, not duplicated. The wizard
(`WixUI_InstallDir` without a licence page, our banner and side art, a first page for the
context) shows Windows' own "files in use" page when Reißbrett is running; a silent install
(`msiexec /qn`) of a running copy may leave the replacement for the next restart, which is why
the in-app update (below) installs only after the app has exited. `packaging/windows/INSTALLATION.md`
has the policy and its checks. Not verified in a real installation from this repository's
tests: the metadata checks never install anything.

### Linux

`packaging/linux/package.sh [--formats "appimage deb rpm tar"]` stages one FHS tree (binaries,
`de.glennski.reissbrett.desktop`, hicolor icons 16–512 px, AppStream metainfo, a
shared-mime-info file for `.figcraft`) and builds every format from it: `.tar.gz`; `.deb` and
`.rpm` with [nfpm](https://nfpm.goreleaser.com/) (`nfpm.yaml` lists the dlopen'd runtime
libraries as dependencies); and an `.AppImage` with update information and a `.zsync`, whose
`AppRun` registers the desktop entry and icons on launch so Wayland docks show the right icon
(`REISSBRETT_NO_DESKTOP_INTEGRATION=1` opts out; covered by `apprun-test.sh`) and runs the bundled
`reissbrett-cli` for `Reissbrett.AppImage cli <args>`.
`flatpak-bundle.sh` repackages the tarball into a `.flatpak` with
`flatpak/de.glennski.reissbrett.bundle.yml` (freedesktop 26.08). `flatpak/de.glennski.reissbrett.yml`
is the from-source manifest for a Flathub submission (not built in CI; vendor crates with
`flatpak-cargo-generator.py` first). Both manifests keep the same runtime and `finish-args`
(packaging-lint checks). Binaries are built on Ubuntu 22.04 and need glibc ≥ 2.35.
The `linux-riscv64` job cross-compiles with `CROSS_ARCH`/`CROSS_TARGET`/`CROSS_COMPILE` and
`EMULATOR=qemu-riscv64` and packages only the tarball (`--formats tar`).

### FreeBSD

The `freebsd` job runs `packaging/freebsd/package.sh` in a FreeBSD 14.3 VM
(`vmactions/freebsd-vm`, pinned by commit) and writes a `/usr/local`-style tarball.
`packaging/freebsd/package.sh --dry-run` checks the layout on any OS with stub binaries
(packaging-lint runs it). `.github/workflows/freebsd.yml` builds, tests and packages nightly.

```sh
tar -xzf reissbrett-<v>-freebsd-x86_64.tar.gz --strip-components 1 -C /usr/local
```

### Web

`packaging/web/package.sh` runs `trunk build --release` in `apps/reissbrett-web` (`Trunk.toml`:
`public_url = "./"`, output `dist/web`), fails if a `.wasm` exceeds 24 MiB, and zips the site
with sample `_headers`/`.htaccess` and the hosting guide. The app uses WebGPU with a WebGL2
fallback; `?webgl` forces WebGL2. 0.1.0: wasm 17.7 MiB raw, 6.7 MiB gzip, 4.4 MiB Brotli.
`apps/reissbrett-web/.cargo/config.toml` builds it with wasm SIMD (`+simd128`), which keeps the
glyph rasterizer's scalar fallback out of the module.

The wasm is built with the size-optimised `web-release` Cargo profile (`opt-level = "s"`, fat
LTO, one codegen unit; `data-cargo-profile` in `apps/reissbrett-web/index.html`) and then
`wasm-opt -Oz`, which needs the wasm features rustc emits by default passed explicitly
(`data-wasm-opt-params`). Sizes: 0.2.0 21.1 MiB and 0.3.0 25.8 MiB (failed the gate; the plugin
interpreter and collaboration code landed) with the desktop `release` profile; 0.3.1 17.2 MiB
with `web-release`. The desktop builds keep `release`.

## Server release assets

The release also carries the server's Docker setup. Both files come from
`packaging/server/package-compose.sh <version>`, run by the `server-docker-files` job after the
draft exists:

| Asset | Contents |
|---|---|
| `reissbrett-server-<v>-docker.zip` | one folder: `docker-compose.yml`, `.env.example`, a `Caddyfile` sample, `README.md` (first start, HTTPS, backups, upgrade) and the licences |
| `docker-compose.yml` | the same compose file on its own |

The compose file is `packaging/server/docker-compose.release.yml` with three tokens filled in: `@VERSION@`
(the version, which is also the image tag), `@IMAGE@` (the image name) and `@GIT_URL@` (the clone
URL of the commented `build:` alternative, `<url>#v<version>`). The script refuses a version that
is not `X.Y.Z` or `X.Y.Z-suffix`, and a template without `@VERSION@` and `@IMAGE@`, so a pinned
version can never be missing. The bundle's own files are in `packaging/server/bundle/`. Both assets
are added to `SHA256SUMS.txt` (and `SHA256SUMS.txt.asc` is signed again with `LINUX_SIGNING_KEY` when
the release is signed).

**The server image.** The `server-image` job builds `packaging/server/Dockerfile` for
`linux/amd64` and `linux/arm64` and pushes `ghcr.io/<owner>/reissbrett-server:<version>`, plus
`:latest` unless the version has a pre-release suffix. `<owner>` is the owner of the repository
that runs the workflow, lower-cased, so a release cut from a fork (`glennski/reissbrett`) names the
fork's image and sources in the compose file; nothing is hard-coded to `storytold`. It uses the
job's `GITHUB_TOKEN` (`packages: write` on that job only) and runs only after the draft exists. The
arm64 half is built under QEMU (`docker/setup-qemu-action`), so expect the job to take far longer
than the native builds; it has a 4 hour limit. The browser client in the image needs the fonts, so the
job checks out craft-fonts at the same pin as the builds and hands it to the Dockerfile as the
build context `craft-fonts`.

A package pushed to ghcr.io for the first time is **private**, and stays private until you change
it: open the package (profile or organisation, Packages, `reissbrett-server`) ▸ Package settings ▸
Change visibility ▸ Public, once. Until then `docker compose pull` needs `docker login ghcr.io`.
The image carries an `org.opencontainers.image.source` label, which links the package to the
repository and its permissions.

**First publish.** Publishing the first release and its image is the maintainer's step; nothing here
runs without a push to `release`. Before it: the Dockerfile and `docker-compose.release.yml` must exist in
`packaging/server/` (the packaging step fails otherwise), the `release` environment needs its secrets
(`LINUX_SIGNING_KEY` among them, optional), and an organisation policy that caps `GITHUB_TOKEN` must
still allow `packages: write`.

## Updates

What the desktop app does when a newer release exists, read from `craft-update` (storytold/craft-libs,
pinned in the root `Cargo.toml`; `crates/update`) and its wiring in `apps/reissbrett` and
`crates/ui-egui/src/dialogs/updates_ui.rs`:

- **It checks by itself** (at start, and Help ▸ Check for Updates): the signed catalog at
  getartcraft.com first, then the GitHub releases of `UPDATE_APP.repo`. The repository is
  `storytold/figcraft` (`craft_update::suite::REISSBRETT`); a catalog entry for another repository
  is ignored.
- **On Windows it installs the MSI itself**, with one click: the prompt's "Update and Restart"
  downloads the MSI, checks its SHA-256 against GitHub's digest or `SHA256SUMS.txt`, and when
  the app closes a helper (a copy of the exe, `--finish-update`) runs `msiexec` in the installed
  copy's own context and starts the app again. A per-user copy updates without a window or a
  permission prompt; an "Everyone" copy shows the installer's progress and asks Windows for
  permission.
- **Only a signed exe updates itself on Windows**: `can_self_update_at` requires a valid
  Authenticode signature on the running exe; an unsigned copy gets "Download" (the release page)
  instead. So the release must be signed (`WINDOWS_CERTIFICATE*` or `AZURE_*`) for the update to
  work at all; the release workflow refuses to release unsigned Windows builds.
- macOS (DMG `.app` copy), AppImage, deb/rpm and Flatpak update the same way; FreeBSD and the
  Nightly (the Launcher's) only get the download link or nothing.

It is not fully silent: the user chooses "Update and Restart" and the app closes once, with its
normal unsaved-work prompt. Nothing installs without that click.

**Releases from a fork are not seen.** `UPDATE_APP.repo` is `storytold/figcraft`, so a build
made from `glennski/reissbrett` offers storytold's releases (through the catalog or the GitHub API),
never the fork's. Reißbrett can fix that in its own code without touching craft-libs: set
`repo: "glennski/reissbrett"` in `UPDATE_APP` (`crates/ui-egui/src/lib.rs`), after which the catalog
entry no longer matches and the check reads the fork's GitHub releases, and the downloads are
checked against that repository. That is a product change, so it is not part of this packaging
change; it needs to be a deliberate choice (a build then no longer follows upstream releases), and
possibly a build-time override such as `REISSBRETT_UPDATE_REPO` that craft-libs does not offer today.

**What craft-libs would have to change** for better behaviour (rule 9/10: not here): an
`App`-level way to say "repository from the build" (a constructor or a runtime override, as the
default server and font have in this repository), and an opt-in automatic install (download in the
background and install at the next exit without the prompt) for apps that want fewer clicks. The
server has no counterpart: the Docker image updates by `docker compose pull`, and the desktop
app's update check never looks at it.

## Secrets

All signing secrets are **`release`-environment secrets** (deployment branches: `release` only),
never repo or org secrets. Names (identical in every app): `APPLE_CERTIFICATE`,
`APPLE_CERTIFICATE_PASSWORD`, `KEYCHAIN_PASSWORD`, `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`,
`WINDOWS_CERTIFICATE`, `WINDOWS_CERTIFICATE_PASSWORD`, `AZURE_TENANT_ID`, `AZURE_CLIENT_ID`,
`AZURE_CLIENT_SECRET`, `AZURE_SIGNING_ENDPOINT`, `AZURE_SIGNING_ACCOUNT`, `AZURE_CERT_PROFILE`.
Each is optional: a missing one gives an unsigned artifact and a `::warning::`. An org admin
provisions the environment, ruleset and secrets, and
adds the repo to the org's Default runner group so `macos-15-xlarge` can pick up the job.

## Checks

- `.github/workflows/ci.yml` (PRs and `main`, Linux only): fmt, clippy `-D warnings`, tests,
  layering, asset attribution, wasm32 check. No macOS in CI (playbook).
- `.github/workflows/packaging-lint.yml` (changes to `packaging/` or workflows): actionlint,
  shellcheck, the AppRun test, a PowerShell parse, the MSI icon check, the FreeBSD dry run, a
  grep for other products' names, xmllint, `desktop-file-validate`, `appstreamcli validate` and
  the Flatpak manifest agreement check.
