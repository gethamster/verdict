---
name: release
description: Change how oss-verdict is built for release, or check that a change still releases.
---

Releases are built by the maintainer's release service (oss-releases) from the maintainer's Git host, not from GitHub. Nothing here publishes: never tag, never add a workflow, never upload an archive. Read `docs/releasing.md` first.

1. The interface is `release.json`: `module`, `build`, `checks`, `variables_argument`, `source_paths`. Keep those five. The service calls `build` and each required check with `--platform`, `--source` and `--variables`, so every function `release.json` names must accept all three.
2. `build(platform, source, variables)` returns a folder with the raw binaries, `LICENSE` and `verdict-<os>-<arch>.tar.gz`, whose payload is `bin/<binary>` and `LICENSE`. Do not rename or move any of them: other builds read these paths.
3. Name every container image by digest (`name:tag@sha256:...`). To move the Rust toolchain, change `rust-toolchain.toml` and `RUST_CHANNEL` and `RUST` in `.dagger/src/verdict_release/main.py` together.
4. A file the build or the tests newly read goes into `source_paths` in `release.json` and, for the checks, into `CARGO_INPUTS` in `.dagger/`. A commit that touches no listed path is not built.
5. A setting the recipe owns (a cargo or rustup path, a linker) goes into `RESERVED`, so a build variable cannot replace it.
6. Prove it: `dagger call build --platform linux/amd64 export --path OUT` and the same for `linux/arm64`. Each must end with the binaries run on that platform. `tar -tzf OUT/verdict-linux-amd64.tar.gz` lists `bin/oss-verdict`, `bin/oss-verdict-server` and `LICENSE`.
7. A product that ships `oss-verdict` inside its own artifact takes this repository as a verified source input, or this build's output as a verified artifact input, in its own recipe. It does not fetch a published archive at build time. That change belongs in that product's repository, not here.
8. Whether a commit was released is the release service's answer, not this repository's. If `main` is not being built, report it to the maintainer: enrollment is their configuration.
