"""Checks and release builds for oss-verdict.

`dagger call check` runs every check in containers, so it gives the same
answer on a laptop and in any CI. Each check is also a function of its own
(`dagger call fmt`, `dagger call test-postgres`, ...).
"""

import asyncio
import json
import re
import tomllib
from typing import Annotated

import dagger
from dagger import DefaultPath, Doc, Ignore, dag, function, object_type

# The files cargo and the tests read. Besides the manifests and the crates,
# the tests read the fixtures, the shipped skill, and three documents they
# check: README.md's quickstart, the Stop hook in docs/coding-agents.md and the
# predicate in docs/verdict-predicate-v1.md. A test that reads a file left out
# here fails, since the file is missing.
CARGO_INPUTS = [
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "crates/",
    "contract/",
    ".verdict/",
    "CONTRIBUTING.md",
    ".github/pull_request_template.md",
    "fixtures/",
    "skills/",
    "README.md",
    "docs/coding-agents.md",
    "docs/verdict-predicate-v1.md",
]
# What the other checks read: the manifest check and the Collector's config.
OTHER_INPUTS = ["scripts/verify-contract.sh", "deploy/local/otel-collector.yaml"]

# Only those files reach the checks, so any other edit, such as most of the
# docs, leaves `dagger call check` answered from Dagger's cache.
Source = Annotated[
    dagger.Directory,
    DefaultPath("/"),
    Ignore(["*", *(f"!{path.rstrip('/')}" for path in CARGO_INPUTS + OTHER_INPUTS)]),
    Doc("The oss-verdict checkout (default: this repository)"),
]

USER = "verdict"
WINDOWS_TARGET = "x86_64-pc-windows-gnu"
ARM_TARGET = "aarch64-unknown-linux-gnu"

# Every build and check starts from these images, named by digest so the same
# source always meets the same toolchain. RUST is the toolchain
# rust-toolchain.toml pins; to move it, change both. SMOKE is where a built
# binary is run once before the build returns it.
RUST_CHANNEL = "1.85.1"
RUST = f"rust:{RUST_CHANNEL}-bookworm@sha256:e51d0265072d2d9d5d320f6a44dde6b9ef13653b035098febd68cce8fa7c0bc4"
SMOKE = "debian:bookworm-slim@sha256:734a72b3d6142a71993b4bc580ca01d8ca687f77a2c422d96a961d3376b179bc"

# Settings the recipe owns. A build variable may not replace them.
RESERVED = {
    "PATH",
    "HOME",
    "CC",
    "RUSTFLAGS",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "CARGO_HOME",
    "CARGO_TARGET_DIR",
    "CARGO_BUILD_JOBS",
    "CARGO_BUILD_TARGET",
    "CARGO_INCREMENTAL",
    "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER",
    "CC_aarch64_unknown_linux_gnu",
    "CXX_aarch64_unknown_linux_gnu",
    "CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS",
}
MINGW = "gcc-mingw-w64-x86-64"

# Cargo's home, its target directory and the copy of the checkout it builds
# share one cache volume per toolchain, kept lean: no debug info and no
# incremental build data, which only a debugger or an editing session uses.
CACHE = "/cache"
LEAN = {"CARGO_INCREMENTAL": "0", "CARGO_PROFILE_DEV_DEBUG": "0", "CARGO_PROFILE_TEST_DEBUG": "0"}

# cargo-nextest runs the test binaries in parallel; the published SHA-256 of
# each pinned release archive.
NEXTEST = "0.9.150"
NEXTEST_SHA256 = {
    "x86_64": "b0959bc64232974224cf9fb22c915845398c0e8668fa7831eb5b43fb1eef781f",
    "aarch64": "9164568e9840c6509177086828ac7d3178c2d8feb0658b4d2bff62fa620e98c8",
}

# The images deploy/local/docker-compose.yml runs.
POSTGRES_IMAGE = "postgres:17"
CLICKHOUSE_IMAGE = "clickhouse/clickhouse-server:25.8.33.6"
COLLECTOR_IMAGE = "otel/opentelemetry-collector-contrib:0.164.0"


# Cargo rebuilds a crate only when its sources are newer than its last build
# in the target cache volume. A checkout can carry older file times, so every
# source file is stamped with the current time first: cargo then recompiles
# the checkout's own crates and reuses the dependencies it already built.
TOUCH_SOURCES = "find /src -path /src/target -prune -o -type f -exec touch {} +\n"


class CheckFailed(Exception):
    pass


# Run every test even after a failure, list only the failures, and print
# their output last, where a failed check shows it.
NEXTEST_ARGS = ["--locked", "--workspace", "--no-fail-fast", "--status-level", "fail", "--failure-output", "final"]

# Brings DST up to date with SRC. Only files whose bytes differ are written,
# so only they get a new time, and files SRC no longer has are removed.
SYNC = """
import os, shutil, stat, sys

def sync(src, dst):
    os.makedirs(dst, exist_ok=True)
    names = set(os.listdir(src))
    for name in set(os.listdir(dst)) - names:
        path = os.path.join(dst, name)
        shutil.rmtree(path) if os.path.isdir(path) else os.remove(path)
    for name in names:
        s, d = os.path.join(src, name), os.path.join(dst, name)
        if os.path.isdir(s):
            if os.path.exists(d) and not os.path.isdir(d):
                os.remove(d)
            sync(s, d)
            continue
        if os.path.isdir(d):
            shutil.rmtree(d)
        with open(s, "rb") as f:
            data = f.read()
        if not os.path.exists(d) or open(d, "rb").read() != data:
            with open(d, "wb") as f:
                f.write(data)
        mode = stat.S_IMODE(os.stat(s).st_mode)
        if stat.S_IMODE(os.stat(d).st_mode) != mode:
            os.chmod(d, mode)

sync(sys.argv[1], sys.argv[2])
"""


def _with_variables(ctr: dagger.Container, variables: str) -> dagger.Container:
    """Set the release service's build variables, a JSON object of strings, in the container."""
    values = json.loads(variables)
    if not isinstance(values, dict) or not all(isinstance(v, str) for v in values.values()):
        raise ValueError("Build variables must be a JSON object of strings")
    for name, value in values.items():
        if name in RESERVED:
            raise ValueError(f"Build variable {name} conflicts with the recipe's execution settings")
        ctr = ctr.with_env_variable(name, value)
    return ctr


def _synced(command: list[str]) -> list[str]:
    """Run `command` in the cache volume's copy of the checkout, after bringing it up to date.

    Cargo rebuilds a crate when its sources are newer than its last build. A
    checkout served from Dagger's cache can carry older file times than a build
    kept in the volume, and cargo would then reuse a stale build. The copy is
    rewritten only where file contents changed, without copying times, so
    cargo rebuilds exactly what changed, as in a local checkout.
    """
    sync = f'python3 /usr/local/lib/sync-checkout.py /checkout {CACHE}/src && cd {CACHE}/src && exec "$@"'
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


def _nextest_totals(output: str) -> tuple[int, int]:
    """Passed and skipped tests from cargo-nextest's summary line."""
    summary = [line for line in output.splitlines() if "Summary [" in line and " run: " in line][-1]
    passed = re.search(r"run: (\d+) passed", summary)
    skipped = re.search(r"(\d+) skipped", summary)
    return int(passed[1]) if passed else 0, int(skipped[1]) if skipped else 0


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
    async def _toolchain(self, source: dagger.Directory, windows: bool = False) -> tuple[str, dagger.Container]:
        """The toolchain rust-toolchain.toml pins, and its channel.

        With `windows`, also mingw-w64 and the Windows target.
        """
        pin = tomllib.loads(await source.file("rust-toolchain.toml").contents())["toolchain"]
        if pin["channel"] != RUST_CHANNEL:
            raise ValueError(
                f"rust-toolchain.toml pins {pin['channel']} but .dagger/ pins the image of {RUST_CHANNEL}: change both"
            )
        ctr = dag.container().from_(RUST)
        if components := pin.get("components"):
            ctr = ctr.with_exec(["rustup", "component", "add", *components])
        if windows:
            install = f"apt-get update -qq && apt-get install -y -qq --no-install-recommends {MINGW}"
            ctr = ctr.with_exec(["sh", "-ec", install + " && rm -rf /var/lib/apt/lists/*"]).with_exec(
                ["rustup", "target", "add", WINDOWS_TARGET]
            )
        return pin["channel"], ctr.with_exec(["useradd", "--create-home", "--uid", "1000", USER])

    async def _rust(
        self, source: dagger.Directory, cargo: bool = False, windows: bool = False, variables: str = "{}"
    ) -> dagger.Container:
        """A container with the pinned toolchain and the checkout at /src.

        Everything runs as an ordinary user, as it would in CI: some tests
        expect a write to fail where root could write.

        With `cargo`, the checkout is at /checkout instead, holding only
        CARGO_INPUTS, and the one cache volume is mounted at /cache; run cargo
        there through `_synced`. Every cargo check uses this volume, and it is
        locked, so the checks build one after another into one target
        directory. Cargo's own lock would not do: it does not cover a test run,
        and another check could relink a test binary while it runs. Only the
        Windows check installs mingw-w64.
        """
        channel, ctr = await self._toolchain(source, windows)
        ctr = _with_variables(ctr, variables)
        if not cargo:
            return ctr.with_directory("/src", source, owner=USER).with_workdir("/src").with_user(USER)
        arch = {"amd64": "x86_64", "arm64": "aarch64"}.get(str(await dag.default_platform()).split("/")[1])
        if arch and not windows:
            archive = f"cargo-nextest-{NEXTEST}-{arch}-unknown-linux-gnu.tar.gz"
            url = f"https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-{NEXTEST}/{archive}"
            ctr = ctr.with_exec(["sh", "-ec", f"""
curl -fsSL -o /tmp/{archive} {url}
echo "{NEXTEST_SHA256[arch]}  /tmp/{archive}" | sha256sum -c --quiet -
tar -xzf /tmp/{archive} -C /usr/local/cargo/bin
rm /tmp/{archive}
"""])
        ctr = ctr.with_new_file("/usr/local/lib/sync-checkout.py", SYNC).with_mounted_cache(
            CACHE,
            dag.cache_volume(f"oss-verdict-cargo-{channel}"),
            sharing=dagger.CacheSharingMode.LOCKED,
            owner=USER,
        )
        env = {"CARGO_HOME": f"{CACHE}/home", "CARGO_TARGET_DIR": f"{CACHE}/target", **LEAN}
        if arch and not windows:
            # Link the many test binaries with the lld that ships with the
            # toolchain, through gcc as usual.
            host = f"{arch}-unknown-linux-gnu"
            gcc_ld = f"/usr/local/rustup/toolchains/{channel}-{host}/lib/rustlib/{host}/bin/gcc-ld"
            env["RUSTFLAGS"] = f"-C link-arg=-fuse-ld=lld -C link-arg=-B{gcc_ld}"
        for name, value in env.items():
            ctr = ctr.with_env_variable(name, value)
        checkout = source.filter(include=CARGO_INPUTS)
        return ctr.with_directory("/checkout", checkout, owner=USER).with_workdir("/checkout").with_user(USER)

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
    async def test(self, source: Source, platform: str = "", variables: str = "{}") -> str:
        """Run the workspace tests. Postgres and ClickHouse tests are left to their own checks.

        The release service calls this as the recipe's `test` check, with the
        release platform and its build variables. The tests run on the
        engine's own platform whatever `platform` says.
        """
        ctr = await self._rust(source, cargo=True, variables=variables)
        # cargo-nextest runs every test cargo test runs except the doc tests,
        # which cargo test --doc then runs; nextest counts ignored tests as skipped.
        ctr = ctr.with_exec(["sh", ".verdict/changes/project-safety/contributing.sh"])
        ran = ctr.with_exec(_synced(["cargo", "nextest", "run", *NEXTEST_ARGS]))
        doc = ran.with_exec(_synced(["cargo", "test", "--locked", "--workspace", "--doc"]))
        passed, skipped = _nextest_totals(await ran.combined_output())
        doc_passed, doc_ignored, _ = _test_totals(await doc.stdout())
        return f"test: ok, {passed + doc_passed} passed, {skipped + doc_ignored} ignored"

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
        skip = "fixture_round_trip_through_collector"
        ctr = await self._rust(source, cargo=True)
        ctr = ctr.with_service_binding("postgres", postgres).with_env_variable(
            "DATABASE_URL", "postgres://postgres:postgres@postgres:5432/oss_verdict"
        )
        # The ignored tests, less the one test that needs ClickHouse, as
        # cargo test -- --ignored --skip runs them, doc tests included.
        ran = ctr.with_exec(_synced([
            "cargo", "nextest", "run", *NEXTEST_ARGS, "--run-ignored", "only", "-E", f"not test({skip})",
        ]))
        doc = ran.with_exec(_synced([
            "cargo", "test", "--locked", "--workspace", "--doc", "--", "--ignored", "--skip", skip,
        ]))
        out = await doc.stdout()
        passed = _nextest_totals(await ran.combined_output())[0] + _test_totals(out)[0]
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
            # A private checkout can have mode 0600. Give the collector
            # ownership of the copy inside its test container.
            .with_file(
                "/etc/otelcol/config.yaml",
                source.file("deploy/local/otel-collector.yaml"),
                owner="10001:10001",
            )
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
    async def contracts(self, source: Source) -> str:
        """Freeze the standing and change contracts in an isolated store without running checks."""
        ctr = await self._rust(source, cargo=True)
        command = [
            "cargo", "run", "--quiet", "--locked", "-p", "verdict", "--",
            "freeze", "--all", "--store", "sqlite:///tmp/contracts.db",
        ]
        result = await ctr.with_exec(_synced(command)).stdout()
        return f"contracts: ok, {len(result.splitlines())} contracts frozen"

    @function
    async def windows(self, source: Source) -> str:
        """Lint every target for Windows (x86_64-pc-windows-gnu, mingw-w64) with clippy.

        This type-checks and lints Windows-only code, but links nothing, so a
        link error shows up only in the release build (`build --platform
        windows/amd64`). The tests cannot run here: there is no Windows to run
        them on.
        """
        ctr = await self._rust(source, cargo=True, windows=True)
        target = ["--locked", "--workspace", "--all-targets", "--target", WINDOWS_TARGET]
        await ctr.with_exec(_synced(["cargo", "clippy", *target, "--", "-D", "warnings"])).sync()
        return f"windows: ok, clippy for {WINDOWS_TARGET} (not linked; tests not run: no Windows host)"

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
            "contracts": self.contracts,
            "test-postgres": self.test_postgres,
            "test-clickhouse": self.test_clickhouse,
            "clippy": self.clippy,
            "windows": self.windows,
        }
        cargo = ["test", "contracts", "test-postgres", "test-clickhouse", "clippy", "windows"]

        async def in_turn() -> list:
            results = []
            for name in cargo:
                try:
                    results.append(await checks[name](source))
                except Exception as e:
                    results.append(e)
            return results

        async def prepare() -> None:
            # Pull the services' images and install the Windows toolchain
            # while the first cargo checks build; the later checks reuse them.
            # A failure here surfaces again in the check that needs it.
            _, windows = await self._toolchain(source, windows=True)
            images = [dag.container().from_(i) for i in (POSTGRES_IMAGE, CLICKHOUSE_IMAGE, COLLECTOR_IMAGE)]
            await asyncio.gather(*(c.sync() for c in [windows, *images]), return_exceptions=True)

        fmt, contract, in_order, _ = await asyncio.gather(
            self.fmt(source), self.contract(source), in_turn(), prepare(), return_exceptions=True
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
    async def build(
        self, platform: str, source: Annotated[dagger.Directory, DefaultPath("/")], variables: str = "{}"
    ) -> dagger.Directory:
        """Build a release for linux/amd64, linux/arm64 or windows/amd64.

        A Linux build returns `oss-verdict`, `oss-verdict-server`, `LICENSE`
        and `verdict-linux-<arch>.tar.gz`, which holds `bin/oss-verdict`,
        `bin/oss-verdict-server` and `LICENSE`. Both binaries are run once on
        the release platform before the build returns. `variables` is a JSON
        object of environment variables for the build.
        """
        if platform == "windows/amd64":
            return self._build_windows(source, variables)
        if platform not in {"linux/amd64", "linux/arm64"}:
            raise ValueError(f"Unsupported release platform: {platform}")
        arm = platform == "linux/arm64"
        name = platform.replace("/", "-")

        # Both Linux releases are compiled in a linux/amd64 container, whatever
        # the host; arm64 is cross-compiled there.
        ctr = dag.container(platform=dagger.Platform("linux/amd64")).from_(RUST)
        if arm:
            install = (
                "apt-get update -qq && apt-get install -y -qq --no-install-recommends"
                " gcc-aarch64-linux-gnu g++-aarch64-linux-gnu libc6-dev-arm64-cross"
            )
            ctr = ctr.with_exec(["sh", "-ec", install + " && rm -rf /var/lib/apt/lists/*"]).with_exec(
                ["rustup", "target", "add", ARM_TARGET]
            )
        ctr = (
            # The image's toolchain, not whatever rust-toolchain.toml would
            # have rustup download.
            ctr.with_env_variable("RUSTUP_TOOLCHAIN", RUST_CHANNEL)
            .with_directory("/src", source, exclude=[".git", "target", "node_modules"])
            .with_workdir("/src")
            # Cargo's registry and target directory persist in cache volumes of
            # this build alone, mounted where the build has always kept them, so
            # the paths cargo embeds in the binaries stay the same and a source
            # change recompiles only the crates it touches.
            .with_mounted_cache(
                "/usr/local/cargo/registry",
                dag.cache_volume("oss-verdict-release-cargo-registry-linux-amd64"),
                sharing=dagger.CacheSharingMode.LOCKED,
            )
            .with_mounted_cache(
                "/src/target",
                dag.cache_volume(f"oss-verdict-release-target-{name}"),
                sharing=dagger.CacheSharingMode.LOCKED,
            )
        )
        if arm:
            ctr = (
                ctr.with_env_variable("CARGO_BUILD_TARGET", ARM_TARGET)
                .with_env_variable("CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER", "aarch64-linux-gnu-gcc")
                .with_env_variable("CC_aarch64_unknown_linux_gnu", "aarch64-linux-gnu-gcc")
                .with_env_variable("CXX_aarch64_unknown_linux_gnu", "aarch64-linux-gnu-g++")
            )
        built = "target/" + (ARM_TARGET + "/" if arm else "") + "release"
        compiled = _with_variables(ctr, variables).with_exec(["sh", "-ec", TOUCH_SOURCES + f"""
cargo build --locked --release -p oss-verdict-cli -p oss-verdict-server
mkdir -p /output /payload/bin
install -m 755 {built}/oss-verdict /output/oss-verdict
install -m 755 {built}/oss-verdict-server /output/oss-verdict-server
install -m 644 LICENSE /output/LICENSE
install -m 755 /output/oss-verdict /output/oss-verdict-server /payload/bin/
install -m 644 LICENSE /payload/LICENSE
tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -C /payload -cf /tmp/verdict.tar bin LICENSE
gzip -n -c /tmp/verdict.tar > /output/verdict-{name}.tar.gz
"""])
        # Run what was built where it will run. The server, started with no
        # settings, says which one it needs and stops.
        await (
            dag.container(platform=dagger.Platform(platform))
            .from_(SMOKE)
            .with_file("/usr/local/bin/oss-verdict", compiled.file("/output/oss-verdict"))
            .with_file("/usr/local/bin/oss-verdict-server", compiled.file("/output/oss-verdict-server"))
            .with_exec(["oss-verdict", "--version"])
            .with_exec(["sh", "-ec", "oss-verdict-server 2>&1 | grep -q OSS_VERDICT_CREDENTIALS"])
            .sync()
        )
        return compiled.directory("/output")

    def _build_windows(self, source: dagger.Directory, variables: str = "{}") -> dagger.Directory:
        """verdict-windows-amd64.zip: bin/oss-verdict.exe, bin/oss-verdict-server.exe and LICENSE, cross-built with mingw-w64.

        Built in a linux/amd64 container like the Linux release, whatever the host,
        and without a timestamp, so the same files give the same archive. The
        build directory and the crates it downloaded are removed in the same
        step, so Dagger's cache keeps only the archive.
        """
        ctr = (
            dag.container(platform=dagger.Platform("linux/amd64"))
            .from_(RUST)
            .with_exec([
                "sh", "-ec",
                f"apt-get update -qq && apt-get install -y -qq --no-install-recommends {MINGW}"
                " && rm -rf /var/lib/apt/lists/*",
            ])
            .with_exec(["rustup", "target", "add", WINDOWS_TARGET])
            .with_env_variable("RUSTUP_TOOLCHAIN", RUST_CHANNEL)
            .with_directory("/src", source, exclude=[".git", "target", "node_modules"])
            .with_workdir("/src")
            # Without this the linker stamps the build time into the .exe.
            .with_env_variable(
                "CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS", "-C link-arg=-Wl,--no-insert-timestamp"
            )
        )
        return (
            _with_variables(ctr, variables)
            .with_exec(["sh", "-ec", f"""
cargo build --locked --release -p oss-verdict-cli -p oss-verdict-server --target {WINDOWS_TARGET}
python3 scripts/package-release.py --target {WINDOWS_TARGET} --bin oss-verdict --bin oss-verdict-server --output /output/verdict-windows-amd64.zip
rm -rf target /usr/local/cargo/registry
"""])
            .directory("/output")
        )
