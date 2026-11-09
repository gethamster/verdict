"""Checks and release builds for oss-verdict.

`dagger call check` runs every check in containers, so it gives the same
answer on a laptop and in any CI. Each check is also a function of its own
(`dagger call fmt`, `dagger call test-postgres`, ...).
"""

import asyncio
import re
import tomllib
from typing import Annotated

import dagger
from dagger import DefaultPath, Doc, Ignore, dag, function, object_type

# What no check reads: git metadata, build output and this module.
Source = Annotated[
    dagger.Directory,
    DefaultPath("/"),
    Ignore([".git", "target", "dist-native", ".dagger", ".local"]),
    Doc("The oss-verdict checkout (default: this repository)"),
]

USER = "verdict"
WINDOWS_TARGET = "x86_64-pc-windows-gnu"
MINGW = "gcc-mingw-w64-x86-64"

# Cargo's home, its target directory and the copy of the checkout it builds
# share one cache volume per toolchain, kept lean: no debug info and no
# incremental build data, which only a debugger or an editing session uses.
CACHE = "/cache"
LEAN = {"CARGO_INCREMENTAL": "0", "CARGO_PROFILE_DEV_DEBUG": "0", "CARGO_PROFILE_TEST_DEBUG": "0"}

# The images deploy/local/docker-compose.yml runs.
POSTGRES_IMAGE = "postgres:17"
CLICKHOUSE_IMAGE = "clickhouse/clickhouse-server:25.8.33.6"
COLLECTOR_IMAGE = "otel/opentelemetry-collector-contrib:0.164.0"


class CheckFailed(Exception):
    pass


def _synced(command: list[str]) -> list[str]:
    """Run `command` in the cache volume's copy of the checkout, after bringing it up to date.

    Cargo rebuilds a crate when its sources are newer than its last build. A
    checkout served from Dagger's cache can carry older file times than a build
    kept in the volume, and cargo would then reuse a stale build. rsync
    --checksum, without copying times, rewrites only the files whose contents
    changed, so cargo rebuilds exactly what changed, as in a local checkout.
    """
    sync = f'mkdir -p {CACHE}/src && rsync -rlpc --delete /checkout/ {CACHE}/src/ && cd {CACHE}/src && exec "$@"'
    return ["sh", "-ec", sync, "synced", *command]


def _shown(command: list[str]) -> str:
    """A command as written above, without the `_synced` wrapper."""
    if command[:2] == ["sh", "-ec"] and command[3:4] == ["synced"]:
        command = command[4:]
    return " ".join(command)


def _tail(text: str, lines: int = 60) -> str:
    return "\n".join(text.rstrip().splitlines()[-lines:])


def _explain(err: dagger.ExecError) -> str:
    """The failing command and what it said: cargo's failed tests, else the end of its output."""
    failed, keep = [], False
    for line in err.stdout.splitlines():
        keep = keep or line == "failures:"
        if keep:
            failed.append(line)
        if line.startswith("test result: FAILED"):
            keep = False
    said = "\n".join(failed) or "\n".join(t for t in (_tail(err.stdout, 30), _tail(err.stderr, 30)) if t)
    return f"{_shown(err.command)} exited {err.exit_code}\n{said}"


def _test_totals(stdout: str) -> tuple[int, int, int]:
    """Sum passed, ignored and filtered-out tests over cargo's `test result:` lines."""
    passed = ignored = filtered = 0
    for m in re.finditer(
        r"test result: ok\. (\d+) passed; \d+ failed; (\d+) ignored; \d+ measured; (\d+) filtered out",
        stdout,
    ):
        passed += int(m[1])
        ignored += int(m[2])
        filtered += int(m[3])
    return passed, ignored, filtered


@object_type
class VerdictRelease:
    async def _rust(self, source: dagger.Directory, cargo: bool = False) -> dagger.Container:
        """A container with the toolchain rust-toolchain.toml pins and the checkout at /src.

        Everything runs as an ordinary user, as it would in CI: some tests
        expect a write to fail where root could write.

        With `cargo`, the checkout is at /checkout instead, mingw-w64 and the
        Windows target are installed, and the one cache volume is mounted at
        /cache; run cargo there through `_synced`. Every cargo check uses this
        same container and volume, and the volume is locked, so the checks
        build one after another into one target directory. Cargo's own lock
        would not do: it does not cover a test run, and another check could
        relink a test binary while it runs.
        """
        pin = tomllib.loads(await source.file("rust-toolchain.toml").contents())["toolchain"]
        channel = pin["channel"]
        ctr = dag.container().from_(f"rust:{channel}-bookworm")
        if components := pin.get("components"):
            ctr = ctr.with_exec(["rustup", "component", "add", *components])
        if cargo:
            install = f"apt-get update -qq && apt-get install -y -qq --no-install-recommends rsync {MINGW}"
            ctr = ctr.with_exec(["sh", "-ec", install + " && rm -rf /var/lib/apt/lists/*"]).with_exec(
                ["rustup", "target", "add", WINDOWS_TARGET]
            )
        ctr = ctr.with_exec(["useradd", "--create-home", "--uid", "1000", USER])
        if not cargo:
            return ctr.with_directory("/src", source, owner=USER).with_workdir("/src").with_user(USER)
        ctr = ctr.with_mounted_cache(
            CACHE,
            dag.cache_volume(f"oss-verdict-cargo-{channel}"),
            sharing=dagger.CacheSharingMode.LOCKED,
            owner=USER,
        )
        for name, value in {"CARGO_HOME": f"{CACHE}/home", "CARGO_TARGET_DIR": f"{CACHE}/target", **LEAN}.items():
            ctr = ctr.with_env_variable(name, value)
        return ctr.with_directory("/checkout", source, owner=USER).with_workdir("/checkout").with_user(USER)

    @function
    async def fmt(self, source: Source) -> str:
        """Check formatting: cargo fmt --check."""
        ctr = await self._rust(source)
        await ctr.with_exec(["cargo", "fmt", "--all", "--check"]).sync()
        return "fmt: ok, every crate is formatted"

    @function
    async def clippy(self, source: Source) -> str:
        """Lint every target with clippy; any warning fails."""
        ctr = await self._rust(source, cargo=True)
        await ctr.with_exec(
            _synced(["cargo", "clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings"])
        ).sync()
        return "clippy: ok, no warnings in any target"

    @function
    async def test(self, source: Source) -> str:
        """Run the workspace tests. Postgres and ClickHouse tests are left to their own checks."""
        ctr = await self._rust(source, cargo=True)
        out = await ctr.with_exec(_synced(["cargo", "test", "--locked", "--workspace", "--no-fail-fast"])).stdout()
        passed, ignored, _ = _test_totals(out)
        return f"test: ok, {passed} passed, {ignored} ignored"

    @function
    async def test_postgres(self, source: Source) -> str:
        """Run the Postgres-backed tests (the ignored ones) against Postgres 17."""
        postgres = (
            dag.container()
            .from_(POSTGRES_IMAGE)
            .with_env_variable("POSTGRES_USER", "postgres")
            .with_env_variable("POSTGRES_PASSWORD", "postgres")
            .with_env_variable("POSTGRES_DB", "oss_verdict")
            .with_exposed_port(5432)
            .as_service(use_entrypoint=True)
        )
        args = ["--ignored", "--skip", "fixture_round_trip_through_collector"]
        ctr = await self._rust(source, cargo=True)
        out = await (
            ctr.with_service_binding("postgres", postgres)
            .with_env_variable("DATABASE_URL", "postgres://postgres:postgres@postgres:5432/oss_verdict")
            .with_exec(_synced(["cargo", "test", "--locked", "--workspace", "--no-fail-fast", "--", *args]))
            .stdout()
        )
        passed, _, _ = _test_totals(out)
        if passed == 0:
            raise CheckFailed("test-postgres: no Postgres-backed test ran\n" + _tail(out))
        return f"test-postgres: ok, {passed} passed against {POSTGRES_IMAGE}"

    @function
    async def test_clickhouse(self, source: Source) -> str:
        """Round-trip fixture spans through the OTel Collector into ClickHouse and read them back.

        REQUIRE_CLICKHOUSE=1 turns a skip into a failure, and so does a test
        that is ignored or a run with no tests.
        """
        clickhouse = (
            dag.container()
            .from_(CLICKHOUSE_IMAGE)
            .with_env_variable("CLICKHOUSE_DB", "otel")
            .with_env_variable("CLICKHOUSE_USER", "otel")
            .with_env_variable("CLICKHOUSE_PASSWORD", "otel")
            .with_env_variable("CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT", "1")
            .with_exposed_port(8123)
            .with_exposed_port(9000)
            .as_service(use_entrypoint=True)
        )
        collector = (
            dag.container()
            .from_(COLLECTOR_IMAGE)
            .with_file("/etc/otelcol/config.yaml", source.file("deploy/local/otel-collector.yaml"))
            .with_service_binding("clickhouse", clickhouse)
            .with_exposed_port(4318)
            .as_service(args=["--config=/etc/otelcol/config.yaml"], use_entrypoint=True)
        )
        # --workspace builds what `test` builds, so this test reuses its build.
        test = ["cargo", "test", "--locked", "--workspace", "--test", "roundtrip_clickhouse"]
        ctr = await self._rust(source, cargo=True)
        out = await (
            ctr.with_service_binding("clickhouse", clickhouse)
            .with_service_binding("otel-collector", collector)
            .with_env_variable("OTLP_HTTP_ENDPOINT", "http://otel-collector:4318")
            .with_env_variable("CLICKHOUSE_URL", "http://otel:otel@clickhouse:8123")
            .with_env_variable("REQUIRE_CLICKHOUSE", "1")
            .with_exec(_synced([
                "sh", "-ec",
                # The Collector takes spans once its ClickHouse exporter is up.
                'for i in $(seq 60); do '
                'curl -sf -o /dev/null -X POST -H "content-type: application/json" '
                "-d '{\"resourceSpans\":[]}' \"$OTLP_HTTP_ENDPOINT/v1/traces\" && exec \"$@\"; "
                'sleep 1; done; echo "the OTel Collector never took spans" >&2; exit 1',
                "wait-for-collector", *test,
            ]))
            .stdout()
        )
        passed, ignored, filtered = _test_totals(out)
        if passed == 0 or ignored or filtered:
            raise CheckFailed(
                f"test-clickhouse: {passed} passed, {ignored} ignored, {filtered} filtered out; "
                "every round-trip test must run\n" + _tail(out)
            )
        return f"test-clickhouse: ok, {passed} round-trip tests passed against {CLICKHOUSE_IMAGE} and {COLLECTOR_IMAGE}"

    @function
    async def contract(self, source: Source) -> str:
        """Check that contract/ matches contract/MANIFEST.sha256."""
        ctr = await self._rust(source)
        return (await ctr.with_exec(["scripts/verify-contract.sh"]).stdout()).strip()

    @function
    async def windows(self, source: Source) -> str:
        """Cross-compile every target for Windows (x86_64-pc-windows-gnu, mingw-w64) and lint it.

        Windows-only code is compiled and linted, but tests cannot run here:
        the container has no Windows to run them on.
        """
        ctr = await self._rust(source, cargo=True)
        target = ["--locked", "--workspace", "--all-targets", "--target", WINDOWS_TARGET]
        await (
            ctr.with_exec(_synced(["cargo", "clippy", *target, "--", "-D", "warnings"]))
            .with_exec(_synced(["cargo", "build", *target]))
            .sync()
        )
        return f"windows: ok, clippy and build for {WINDOWS_TARGET} (tests not run: no Windows host)"

    @function
    async def check(self, source: Source) -> str:
        """Run every check; fail if any fails.

        fmt and contract run beside the cargo checks, which run one after
        another in the shared cache volume.
        """
        checks = {
            "fmt": self.fmt,
            "contract": self.contract,
            "test": self.test,
            "test-postgres": self.test_postgres,
            "test-clickhouse": self.test_clickhouse,
            "clippy": self.clippy,
            "windows": self.windows,
        }
        cargo = ["test", "test-postgres", "test-clickhouse", "clippy", "windows"]

        async def in_turn() -> list:
            results = []
            for name in cargo:
                try:
                    results.append(await checks[name](source))
                except Exception as e:
                    results.append(e)
            return results

        fmt, contract, in_order = await asyncio.gather(
            self.fmt(source), self.contract(source), in_turn(), return_exceptions=True
        )
        if isinstance(in_order, BaseException):
            raise in_order
        results = [fmt, contract, *in_order]
        lines, failures = [], []
        for name, result in zip(checks, results):
            if isinstance(result, BaseException):
                lines.append(f"FAIL  {name}")
                detail = _explain(result) if isinstance(result, dagger.ExecError) else str(result)
                failures.append(f"--- {name}\n{detail}")
            else:
                lines.append(f"ok    {result}")
        summary = "\n".join(lines)
        if failures:
            raise CheckFailed(f"{len(failures)} of {len(checks)} checks failed\n{summary}\n\n" + "\n\n".join(failures))
        return f"all {len(checks)} checks passed\n{summary}"

    @function
    def build(
        self, platform: str, source: Annotated[dagger.Directory, DefaultPath("/")]
    ) -> dagger.Directory:
        """Build the release archive for linux/amd64 or windows/amd64.

        It holds `oss-verdict`, `oss-verdict-server` and LICENSE.
        """
        if platform == "windows/amd64":
            return self._build_windows(source)
        if platform != "linux/amd64":
            raise ValueError(f"Unsupported release platform: {platform}")

        return (
            dag.container(platform=dagger.Platform(platform))
            .from_("rust:1.85.1-bookworm")
            .with_directory("/src", source, exclude=[".git", "target", "node_modules"])
            .with_workdir("/src")
            .with_exec(["sh", "-ec", """
cargo build --locked --release -p oss-verdict-cli -p oss-verdict-server
mkdir -p /out /package
install -m 755 target/release/oss-verdict /package/oss-verdict
install -m 755 target/release/oss-verdict-server /package/oss-verdict-server
install -m 644 LICENSE /package/LICENSE
tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -C /package -cf /tmp/verdict.tar oss-verdict oss-verdict-server LICENSE
gzip -n -c /tmp/verdict.tar > /out/verdict-linux-amd64.tar.gz
"""])
            .directory("/out")
        )

    def _build_windows(self, source: dagger.Directory) -> dagger.Directory:
        """verdict-windows-amd64.zip: oss-verdict.exe, oss-verdict-server.exe and LICENSE, cross-built with mingw-w64.

        Built in a linux/amd64 container like the Linux release, whatever the host,
        and without a timestamp, so the same files give the same archive. The
        build directory and the crates it downloaded are removed in the same
        step, so Dagger's cache keeps only the archive.
        """
        return (
            dag.container(platform=dagger.Platform("linux/amd64"))
            .from_("rust:1.85.1-bookworm")
            .with_exec([
                "sh", "-ec",
                f"apt-get update -qq && apt-get install -y -qq --no-install-recommends {MINGW}"
                " && rm -rf /var/lib/apt/lists/*",
            ])
            .with_exec(["rustup", "target", "add", WINDOWS_TARGET])
            .with_directory("/src", source, exclude=[".git", "target", "node_modules"])
            .with_workdir("/src")
            # Without this the linker stamps the build time into the .exe.
            .with_env_variable(
                "CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS", "-C link-arg=-Wl,--no-insert-timestamp"
            )
            .with_exec(["sh", "-ec", f"""
cargo build --locked --release -p oss-verdict-cli -p oss-verdict-server --target {WINDOWS_TARGET}
python3 scripts/package-release.py --target {WINDOWS_TARGET} --bin oss-verdict --bin oss-verdict-server --output /out/verdict-windows-amd64.zip
rm -rf target /usr/local/cargo/registry
"""])
            .directory("/out")
        )
