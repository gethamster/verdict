# Releasing

Prebuilt binaries come from `.github/workflows/release.yml`. [dist](https://github.com/axodotdev/cargo-dist) 0.34.0 generates that workflow from `dist-workspace.toml`.

## Publishing a release

Push a tag that is `v` followed by the `version` in `[workspace.package]` of the root `Cargo.toml`, exactly, including any pre-release suffix:

```sh
git tag v0.1.0            # version = "0.1.0"
git push origin v0.1.0
```

Version `0.2.0-rc.1` is tagged `v0.2.0-rc.1`. It is published as a pre-release, which GitHub never marks as the latest release, so the README's install commands skip it. A tag that doesn't match the version fails the workflow's first job, and nothing is published.

The workflow builds `oss-verdict` and `oss-verdict-server` for `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` and `x86_64-pc-windows-msvc`. It then creates a GitHub release with the archives, the shell and PowerShell installers, and SHA-256 checksums. If any target fails to build, nothing is published. On pull requests the workflow only runs `dist plan`.

## Changing the release setup

Edit `dist-workspace.toml`, then run `dist generate`. That rewrites `release.yml`, so re-apply the hand-edited token permissions described at the top of that file: the workflow defaults to `contents: read`, and only the `host` job gets `contents: write` and `GH_TOKEN`. Then check that `dist plan` passes.
