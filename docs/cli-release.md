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
  scoop      bucket/eda.json in edagents/scoop-bucket (scoop-manifest builds it first)
  npm        @edagents/eda and six platform packages (npm-pack, then npm-smoke on each OS)
  nuget      EdAgents.Eda, a .NET tool (nuget-pack, then nuget-smoke on each OS)
```

The channels that need every archive wait for `build`: `release`, `pypi`, `homebrew`, `scoop`, `npm`
and `nuget`. A missing macOS runner therefore delays all of them together instead of leaving one
channel ahead of the rest.

## One-time setup

1. PyPI, a pending publisher for `ed-agent-cli`: owner `edagents`, repository `ed`, workflow
   `release-cli.yml`, environment `pypi`.
2. The `pypi` environment on `edagents/ed` allows deployments from `main`, `v*` and `cli-v*`.
3. `edagents/homebrew-tap` exists (public) and `edagents/ed` has the secret `HOMEBREW_TAP_TOKEN`: a
   fine-grained token with Contents read and write on that repository only.
4. `edagents/scoop-bucket` exists (public) and `edagents/ed` has the secret `SCOOP_BUCKET_TOKEN`: a
   fine-grained token with Contents read and write on that repository only.
5. NuGet, a trusted publishing policy for `EdAgents.Eda`: owner `edagents`, repository `ed`, workflow
   `release-cli.yml`. `edagents/ed` has the secret `NUGET_USER`, the nuget.org profile name that owns
   the policy (not an email address).
6. npm, a trusted publisher on each of the seven packages, all with repository `edagents/ed` and
   workflow `release-cli.yml`: `@edagents/eda`, `@edagents/eda-darwin-arm64`,
   `@edagents/eda-darwin-x64`, `@edagents/eda-linux-arm64`, `@edagents/eda-linux-x64`,
   `@edagents/eda-win32-arm64` and `@edagents/eda-win32-x64`. There is no npm token. A package needs
   its publisher before its first publish, so add the publisher for any new platform package first.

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
assets, no commit when the manifest or formula is unchanged, and npm and NuGet check the registry
first). A fix to the workflow needs a new run from the fixed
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
| `SCOOP_BUCKET_TOKEN is not set` | The secret is missing on `edagents/ed`. |
| `ENEEDAUTH` on one npm package | That package has no trusted publisher for `release-cli.yml`, or it was added after the run started. Add it, then `gh run rerun <id> --failed`. |
| NuGet login or push is refused | The trusted publishing policy or `NUGET_USER` is wrong. |
| `The job was not acquired by Runner` | No macOS arm64 runner was free for 15 minutes. Nothing ran. `rerun-runner-shortage.yml` reruns it twice; otherwise `gh run rerun <id> --failed`. |
| The release is half published | A channel job failed and the others went ahead. Rerun the failed jobs; the finished channels skip what they already published. |
