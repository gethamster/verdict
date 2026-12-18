# Contribute to Verdict

## Report a problem

Use [GitHub Issues](https://github.com/gethamster/verdict/issues) for bugs and feature requests after public release. Search the existing issues first.

For a bug, include the following information.

- The output of `oss-verdict --version`, your operating system and the type of store.
- A small example that reproduces the problem.
- The command, the expected result, the actual result and the exit code.

Remove credentials, private file names and sensitive data. A failed check can include output from the project. For a possible security problem, contact a maintainer privately. Keep sensitive details out of public issues and pull requests.

For a feature, describe the task and the result you need. Include an example of the command or output if possible.

## Make a change

1. Fork the repository and create a branch from `main`.
2. Read [the project guide](AGENTS.md) for the layout and conventions.
3. Add a test that shows the expected behavior. Run it before and after the change.
4. Update the [CLI guide](docs/cli.md) and the [agent instructions](skills/oss-verdict/SKILL.md) if the command changes.
5. Run the checks below.
6. Open a [pull request](https://github.com/gethamster/verdict/pulls). Describe the problem, the change and the evidence. List any checks that you could not run.

Keep the files in `contract/` unchanged. If a frozen test is incorrect, report the problem to a maintainer. Only a maintainer can approve a change and update the manifest.

## Check the change

Run these commands from the repository root. The Rust toolchain is in [rust-toolchain.toml](rust-toolchain.toml).

```sh
scripts/verify-contract.sh
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
```

The workspace test command skips tests that need a separate service. For the [full checks](docs/ci-and-gates.md#this-repositorys-own-checks), install Docker and the version of Dagger in [dagger.json](dagger.json).

```sh
dagger call check
```

The full checks include PostgreSQL, the OpenTelemetry Collector, ClickHouse and a Windows compilation check. Windows runtime tests require a Windows host.
