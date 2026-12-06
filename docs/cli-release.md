# Releasing the CLI (`eda`)

`eda` lives in `crates/ed-cli` (package `ed-agent-cli`). It has its own version and its own tags,
`cli-vX.Y.Z`, apart from the SDK's `vX.Y.Z`. Nothing about it goes to crates.io (`publish = false`).

A `cli-v*` tag runs `.github/workflows/release-cli.yml`:

```
cli-vX.Y.Z
  verify     tag matches crates/ed-cli/Cargo.toml, changelog has the section
  notices    third-party licenses (cargo-about)
  build      6 archives: macOS arm64 and x64, Linux arm64 and x64, Windows x64 and arm64
  wheels     5 maturin wheels (no Windows arm64)
  release    GitHub release cli-vX.Y.Z: archives, .sha256, checksums.txt, wheels (not "latest")
  pypi       ed-agent-cli wheels, Trusted Publishing from the `pypi` environment
  homebrew   Formula/eda.rb in edagents/homebrew-tap
```

## One-time setup

1. PyPI, a pending publisher for `ed-agent-cli`: owner `edagents`, repository `ed`, workflow
   `release-cli.yml`, environment `pypi`.
2. The `pypi` environment on `edagents/ed` allows deployments from `main`, `v*` and `cli-v*`.
3. `edagents/homebrew-tap` exists (public) and `edagents/ed` has the secret `HOMEBREW_TAP_TOKEN`: a
   fine-grained token with Contents read and write on that repository only.

## Release

1. Set `version` in `crates/ed-cli/Cargo.toml`, run `cargo check` to update `Cargo.lock`, and add a
   `## X.Y.Z` section to `packaging/eda/CHANGELOG.md`. That section becomes the release notes.
2. PR to `development`, merge.
3. Dry run: run **Release CLI (eda)** from the Actions tab on `development` with `publish` off. It
   builds and tests everything and publishes nothing.
4. Tag the merge commit and push the tag. The tag publishes.

   ```sh
   git tag -a cli-vX.Y.Z <merge-sha> -m "eda X.Y.Z"
   git push origin cli-vX.Y.Z
   ```

## Republishing

Each channel skips what is already published (`skip-existing` on PyPI, `--clobber` on release
assets, no commit when the formula is unchanged). A fix to the workflow needs a new run from the fixed
ref, because "Re-run jobs" replays the old file. Run it by hand with the existing tag:

```sh
gh workflow run release-cli.yml --ref development -f tag=cli-vX.Y.Z -f publish=true
```

## Failures to expect

| Symptom | Cause |
|---|---|
| `tag ... does not match crates/ed-cli version` | The tag and `crates/ed-cli/Cargo.toml` disagree. |
| `invalid-publisher` (PyPI) | No pending publisher for `edagents/ed`, `release-cli.yml` and environment `pypi`. |
| `Environment protection rules` on `pypi` | The environment doesn't allow `cli-v*` tags. |
| `HOMEBREW_TAP_TOKEN is not set` | The secret is missing on `edagents/ed`. |

## Not run yet

Cross-compiling `aws-lc-sys` for Windows arm64 and the arm64 Linux runners are the likely trouble
spots. The dry run is there to find them.
