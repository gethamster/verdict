# Releasing

The maintainer's release service builds every merged head of `main`. It reads `release.json` and runs the module's `build` function (`dagger call build --platform linux/amd64`).

- **Version.** A release is identified by its source commit. There are no git tags.
- **Contents.** The Linux and Windows archives hold `oss-verdict`, `oss-verdict-server` and `LICENSE`.
- **Linux x86_64** (`verdict-linux-amd64.tar.gz`) is published to the maintainer's release channels.
- **macOS arm64** has a native build, declared in `.dagger/native.json`, whose archive holds `oss-verdict` and `LICENSE`. It is not published yet.
- **Windows x86_64** builds with `dagger call build --platform windows/amd64` (`verdict-windows-amd64.zip`). It has no publish target yet.

`release.json` declares no checks, so a release does not run them. Run `dagger call check` before merging ([how](ci-and-gates.md#this-repositorys-own-checks)).
