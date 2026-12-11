---
name: release
description: Cut a release of the onde-ed Rust workspace. Covers version bumping, the release branch/PR flow, tagging, and the three tag-triggered GitHub Actions (crates.io, PyPI and Swift XCFramework). Use when asked to create, cut, or publish a release.
allowed-tools: Read, Write, Edit, Glob, Grep, Bash
user-invocable: true
---

# Skill: Release

## What This Skill Covers

How to cut a release of the `onde-ed` Cargo workspace: bumping the version,
landing it through the branch/PR flow, tagging, and what the two tag-triggered
workflows do automatically afterwards.

## The one-number rule

The whole workspace releases on **one version**. Every crate declares
`version.workspace = true`, so a release changes exactly one source of truth:
the root `Cargo.toml`.

```toml
[workspace.package]
version = "X.Y.Z"
```

Plus the internal path dependencies in the same file, which pin the version
explicitly:

```toml
ed-agent        = { version = "X.Y.Z", path = "crates/ed-agent" }
ed-mcp          = { version = "X.Y.Z", path = "crates/ed-mcp" }
ed-acp          = { version = "X.Y.Z", path = "crates/ed-acp" }
ed-acp-tauri    = { version = "X.Y.Z", path = "crates/ed-acp-tauri" }
ed-acp-tui      = { version = "X.Y.Z", path = "crates/ed-acp-tui" }
ed-acp-testkit  = { version = "X.Y.Z", path = "crates/ed-acp-testkit" }
ed-a2a          = { version = "X.Y.Z", path = "crates/ed-a2a" }
ed-onde-account = { version = "X.Y.Z", path = "crates/ed-onde-account" }
ed-claude       = { version = "X.Y.Z", path = "crates/ed-claude" }
```

Bump all of these together. The crate manifests under `crates/*/Cargo.toml`
need no edits.

## Versioning

Semver. Given the current `X.Y.Z`:
- **patch** (`Z+1`) — bug fixes, internal changes, no API additions.
- **minor** (`Y+1`, `Z=0`) — backwards-compatible API additions.
- **major** (`X+1`, `Y=Z=0`) — breaking changes.

## Step-by-step

The base branch is **`development`**; `main` is the promoted/stable branch.
Releases land on `development` first, get tagged, then `development` is promoted
to `main`.

### 1. Branch off `development`

```sh
git checkout development && git pull
git checkout -b release/X.Y.Z
```

### 2. Bump the version

Edit the root `Cargo.toml` (`[workspace.package] version` and the internal
`ed-*` path-dependency versions). A quick way, run from the repo root:

```sh
sed -i '' 's/OLD\.VER\.SION/X.Y.Z/g' Cargo.toml
```

### 3. Refresh the lockfile and verify

```sh
cargo check --workspace   # updates Cargo.lock, catches breakage
```

`cargo fmt --all -- --check`, `cargo test --locked --workspace`, and
`cargo clippy --locked --workspace --all-targets -- -D warnings` must all pass —
the release workflow re-runs them and fails the publish otherwise.

### 4. Commit and push

```sh
git add Cargo.toml Cargo.lock
git commit -m "Release X.Y.Z: bump the workspace"
git push
```

Commit subject convention: `Release X.Y.Z: bump the workspace`.

### 5. Open the release PR → `development`

```sh
gh pr create --base development --head release/X.Y.Z \
  --title "Release X.Y.Z" --body "..."
gh pr edit <n> --add-assignee <you> --add-reviewer <reviewer>
```

### 6. Merge, then tag the merge commit

After approval, merge the PR, update local `development`, and tag **the merge
commit** (this is what every historical release tag points at). If other PRs
merged into `development` after the release PR and belong in the release, tag
the head of `development` instead.

Give the merge commit a body that credits Eda. GitHub writes the merge commit's
message itself and copies nothing from the PR description or the branch's
commits, so the trailer has to be passed here. Take `<eda-version>` from
`crates/ed-cli/Cargo.toml`. `noreply@edagents.dev` is a verified email on the
`eda-cli` GitHub account, so the trailer links to it.

```sh
gh pr merge <n> --merge --body "Release X.Y.Z

Co-Authored-By: Eda v<eda-version> <noreply@edagents.dev>"
git checkout development && git pull
git tag vX.Y.Z <merge-sha>
git push origin vX.Y.Z
```

> The tag name carries a `v` prefix (`vX.Y.Z`); the workspace version does not
> (`X.Y.Z`). The workflows strip the `v` when comparing, so they must match on
> the numeric part.

### 7. Promote `development` → `main`

`promote-main.yml` does this once the release is on crates.io, PyPI and
ed-swift, so there is normally nothing to do. **Do not open a
`development` → `main` PR**: the repository deletes head branches on merge
("Automatically delete head branches"), so merging one deletes `development`.
An open PR with `development` as its head also makes GitHub treat the next
release PR into `development` as stacked, and `gh pr merge` can refuse it.

The workflow runs `scripts/promote-main.sh`, which fast-forwards `main` to the
newest release tag. If it did not run or failed:

```sh
DRY_RUN=1 scripts/promote-main.sh   # says what is still missing
gh workflow run promote-main.yml -R edagents/ed
```

It needs the `PROMOTE_MAIN_TOKEN` secret (contents and workflows write) for a
release that changes `.github/workflows`. Without it, run
`scripts/promote-main.sh` from your own checkout.

If `main` has commits that are not on `development`, stop and bring them onto
`development` first. Never force-push `main`.

A push made with `PROMOTE_MAIN_TOKEN` or by hand runs `ci.yml` on `main` as a
final green check.

## What the tag triggers

Pushing a `vX.Y.Z` tag fires **three** workflows: crates.io, Swift, and
`release-sdk-python.yml`, which builds the `edagents` wheels and publishes them to
PyPI. The crates.io and Swift workflows start with a `preflight`
job that validates the tag matches the `ed-agent` version in `Cargo.toml`, then
runs fmt + test + clippy. If the version and tag disagree, the release fails
here — this is the safety net for step 6.

### `release-sdk-rust.yml` → crates.io

- Preflight packages and verifies every publishable crate with
  `cargo package --workspace`, which resolves the inter-crate deps among
  themselves.
- Publishes crates in dependency order to crates.io with `--no-verify`.
- `cargo workspaces plan --skip-published` makes re-runs safe: a run that dies
  mid-publish only publishes the crates still missing from the registry.
- Workspace-member dev-deps must be path-only (`foo = { path = "../foo" }`), not
  `foo.workspace = true`. cargo-workspaces strips dev-deps that carry a version,
  which changes `Cargo.lock` and fails the `--locked` publish (ed-claude 1.4.0).
- The trusted-publishing token lasts about 30 minutes. Verifying each crate
  during the publish outlasted it in v1.5.0, v1.6.1 and v1.7.0 (`403 Invalid
  authentication token`), so the publish job only uploads. Keep verification in
  preflight. cargo-workspaces 0.4.2 can exit 0 on a rejected upload, so a final
  step checks every planned crate against the crates.io index and fails the job
  if one is missing. Fix a failed run by dispatching the workflow again on the
  same tag (see below).

### `release-sdk-swift.yml` → XCFramework + `ed-swift`

- Builds the `EdFramework.xcframework` for Apple targets (~2h20m build;
  **not** cancel-in-progress — killing it leaves half-published state).
- Creates a GitHub Release with the xcframework zip + checksum as assets.
- Checks out `edagents/ed-swift`, rewrites `Package.swift` with the new
  release URL + checksum, copies the generated `ed_agent_ffi.swift`, commits,
  pushes to `ed-swift` `main`, and tags it `vX.Y.Z`.

## Adding a new crate

crates.io only allows a trusted publisher on a crate that already exists
(RFC 3691), so a new crate's first version goes up by hand, before the tag that
would publish it:

1. Create a token with scope `publish-new` only, crate pattern set to the new
   crate, expiry 1 day. Keep it in `CARGO_REGISTRY_TOKEN` for one command; never
   write it to `~/.cargo/credentials.toml`.
2. Publish the first version. If the crate needs an API that the last published
   `ed-acp` lacks, it won't compile against the registry, so publish a
   placeholder `0.0.1` (empty `lib.rs`, same license and metadata) from a
   scratch directory. A caret requirement such as `"1.4"` never selects it.
3. Revoke the token.
4. On the crate's Settings → Trusted Publishing, add a GitHub publisher: owner
   `edagents`, repository `ed`, workflow `release-sdk-rust.yml`, and the
   same environment as `ed-acp`. Check the owners match `ed-acp`'s.
5. Tag as usual. The real crate then publishes through OIDC.

## When a job is abandoned

A macOS job can wait 15 minutes for a runner and end with "The job was not
acquired by Runner of type hosted even after multiple attempts". The run shows
`abandoned`, and `CI status` fails with it. Nothing ran, so nothing is half
published. This hit `ci.yml` on `main`, the crates.io `publish` job and the
Python `darwin-arm64` wheel on v1.8.0. Rerun each one:

```sh
gh run rerun <run-id> -R edagents/ed --failed
```

Read the log before rerunning a job that did start. A job that failed in a step
is a real failure or a network flake (v1.8.0 hit `Could not resolve host:
ghcr.io` while `brew install uv` ran), and only the second kind is fixed by a
rerun.

## When PyPI signing fails

The publish job signs attestations before it uploads, and fails with
`500 Server Error ... rekor.sigstore.dev/api/v1/log/entries` when Sigstore's
transparency log is down (v1.9.0). Nothing was uploaded. Rerunning while it is
still down fails the same way (six attempts on v1.9.0), so wait until
<https://status.sigstore.dev> no longer says degraded, then
`gh run rerun <run-id> -R edagents/ed --failed`.

## Manual / recovery runs

The crates.io and Swift workflows have a `workflow_dispatch` with a `publish` boolean and a
`release_tag` input. Use this to re-publish an existing tag if a run failed
after tagging — e.g. the crates.io publish succeeded but the Swift build timed
out. Point it at the existing `vX.Y.Z` tag; the crates.io re-run skips anything
already on the registry.

The Swift workflow does not check out `release_tag` (#109), so dispatch it with
the tag as the ref: `gh workflow run release-sdk-swift.yml --ref vX.Y.Z -f
publish=true -f release_tag=vX.Y.Z`.

## Toolchain

The Rust toolchain is pinned in `rust-toolchain.toml` (currently `1.94.0`).
Workflows read `channel` from it, so a toolchain bump is a normal source change,
not release-time config.

## Checklist

- [ ] On a `release/X.Y.Z` branch off `development`.
- [ ] Root `Cargo.toml`: `[workspace.package] version` + all `ed-*` path deps bumped.
- [ ] `cargo check --workspace` run (Cargo.lock updated).
- [ ] fmt / test / clippy all green locally.
- [ ] Commit `Release X.Y.Z: bump the workspace`.
- [ ] PR → `development`, reviewed, merged.
- [ ] `vX.Y.Z` tag on the merge commit, pushed.
- [ ] The three tag workflows green (crates.io, Swift, PyPI).
- [ ] `main` fast-forwarded to the tag by `promote-main.yml` (no PR).
- [ ] Issues the release fixes are closed by hand. `Closes #N` only fires when a PR
      merges into the default branch (`main`), and these PRs merge into `development`.
