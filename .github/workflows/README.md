# CI / Release workflows

Two workflows build the 5 single-file `autopt` executables. The Rust binary
**embeds `web/dist`** (rust-embed), so every build first builds the Svelte
frontend with bun, then `cargo build` per target.

## Targets (5)

| Artifact name              | Target triple                | Runner / method                  |
| -------------------------- | ---------------------------- | -------------------------------- |
| `autopt-linux-x64`         | `x86_64-unknown-linux-musl`  | ubuntu + `cross` (static musl)   |
| `autopt-linux-arm64`       | `aarch64-unknown-linux-musl` | ubuntu + `cross` (static musl)   |
| `autopt-windows-x64.exe`   | `x86_64-pc-windows-msvc`     | windows native                   |
| `autopt-windows-arm64.exe` | `aarch64-pc-windows-msvc`    | windows, `rustup target add`     |
| `autopt-macos-arm64`       | `aarch64-apple-darwin`       | macos-15 (Apple silicon, native) |

## `ci.yml` — in-branch validation (run this first)

Manually triggered, builds all 5 targets, uploads each as a GitHub Actions
artifact. **No signing, no release, no asset-mirror push.** Run it to confirm a
branch builds everywhere before tagging.

How to run:

1. GitHub → **Actions** tab → **CI** workflow.
2. **Run workflow** → enter the branch / tag / commit in the **ref** input → run.
3. Download per-target artifacts from the finished run's summary page.

It also runs automatically on pushes to `feat/**`, `fix/**`, `chore/**`
branches (optional; comment out the `push:` block in `ci.yml` to disable).

## `release.yml` — tag-triggered distribution

Fires on **push of a tag matching `v*`** (e.g. `v0.1.0`) or when a GitHub
Release is **published**. It:

1. Builds the frontend + all 5 targets.
2. **Best-effort self-signs** the platform binaries (non-fatal):
   - Windows: Authenticode self-sign via `New-SelfSignedCertificate` + `signtool`.
   - macOS: ad-hoc `codesign -s -`.
   - **Self-signing does NOT remove SmartScreen / Gatekeeper warnings** — it
     only adds an integrity/identity marker. No notarization, no paid cert.
3. **Publishes to `Well2333/asset-mirror`**: copies the 5 binaries into
   `autopt/v<version>/` (version = tag without leading `v`), commits, pushes.
   jsDelivr then serves them at
   `https://cdn.jsdelivr.net/gh/Well2333/asset-mirror@<tag>/autopt/v<version>/<file>`
   (use a version tag, not a branch, for an immutable / permanently-cached URL).
4. **Creates a GitHub Release** on this repo with the 5 binaries attached and
   auto-generated notes (built-in `GITHUB_TOKEN`).

To cut a release:

```bash
git tag v0.1.0
git push origin v0.1.0
```

## Required setup

- **Secret `ASSET_MIRROR_TOKEN`** (repo → Settings → Secrets and variables →
  Actions): a Personal Access Token with **write access to
  `Well2333/asset-mirror`**. The built-in `GITHUB_TOKEN` cannot push to another
  repo, so this is mandatory for the asset-mirror step.
  - Fine-grained PAT: grant **Contents: Read and write** scoped to
    `Well2333/asset-mirror`, or
  - Classic PAT: `repo` scope.
- **Workflow permissions**: the Release step needs `contents: write` on this
  repo (already declared in `release.yml`). Ensure repo → Settings → Actions →
  Workflow permissions allows it (Read and write, or rely on the per-workflow
  `permissions:` block).

## Notes

- No checksum / sha256 manifest is generated (deliberate maintainer decision).
- TLS is rustls and SQLite uses bundled libsqlite3-sys, so **no OpenSSL / no
  system SQLite** is needed on any runner.
