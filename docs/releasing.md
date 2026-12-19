# Releasing

The maintainer's release service ([oss-releases](https://github.com/gethamster/oss-releases)) builds every merged head of `main` from the maintainer's Git host. A tag, a GitHub release or a workflow file does nothing: the recipe in `release.json` is the whole interface.

- **Version.** A release is identified by its source commit. There are no git tags.
- **Recipe.** `release.json` names the Dagger module (`.`), its `build` function, the checks a release may require (`test`), the argument that takes build variables (`variables`) and `source_paths`, the files a build reads. A commit that changes none of those files is not built again, so a new file the build or the tests read must be added to `source_paths`.
- **Build.** `dagger call build --platform linux/amd64 export --path out` is what the service runs. `build(platform, source, variables)` returns a folder with `oss-verdict`, `oss-verdict-server`, `LICENSE` and `verdict-linux-amd64.tar.gz`. The archive holds `bin/oss-verdict`, `bin/oss-verdict-server` and `LICENSE`. Before returning, the build runs both binaries once on the release platform.
- **Platforms.** `linux/amd64` and `linux/arm64` (`verdict-linux-arm64.tar.gz`), both compiled in a `linux/amd64` container. `windows/amd64` gives `verdict-windows-amd64.zip` with the same layout and `.exe` files; it has no publish target yet.
- **Variables.** `variables` is a JSON object of strings, set as environment variables in the build and in the `test` check. A variable that names a setting the recipe owns, such as `CARGO_TARGET_DIR` or `RUSTUP_TOOLCHAIN`, is refused.
- **Images.** The toolchain image and the image the binaries are run in are named by digest in `.dagger/src/verdict_release/main.py`. The toolchain is the one `rust-toolchain.toml` pins; a check fails if the two disagree, so change both together.
- **Upgrade note.** Repeating a gate on the same files with `--no-reuse` can now require `verdict:redo`. See the [CI upgrade instructions](ci-and-gates.md#upgrade-note-for-ci-runners) before you update an automatic retry job.
- **Checks.** A release runs the checks its configuration requires, out of those `release.json` declares. `test` checks the contribution instructions and runs the workspace tests. Run `dagger call check` before merging for the rest ([how](ci-and-gates.md#this-repositorys-own-checks)).
- **macOS arm64** has a native build, declared in `.dagger/native.json`, whose archive holds `bin/oss-verdict` and `LICENSE`. It is not published yet.

## Inside another product's build

A product that ships `oss-verdict` inside its own artifact does not download a published archive. Its build takes this repository as a source input pinned to a commit, or the build's output as an artifact input, both of which the release service verifies before the build starts. The raw `oss-verdict` binary in the build's output is there for that use.
