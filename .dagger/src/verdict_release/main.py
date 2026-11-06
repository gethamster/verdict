from typing import Annotated

import dagger
from dagger import DefaultPath, dag, function, object_type


@object_type
class VerdictRelease:
    @function
    def build(
        self, platform: str, source: Annotated[dagger.Directory, DefaultPath("/")]
    ) -> dagger.Directory:
        if platform != "linux/amd64":
            raise ValueError(f"Unsupported release platform: {platform}")

        return (
            dag.container(platform=dagger.Platform(platform))
            .from_("rust:1.85.1-bookworm")
            .with_directory("/src", source, exclude=[".git", "target", "node_modules"])
            .with_workdir("/src")
            .with_exec(["sh", "-ec", """
cargo build --locked --release -p oss-verdict-cli
mkdir -p /out /package
install -m 755 target/release/oss-verdict /package/oss-verdict
install -m 644 LICENSE /package/LICENSE
tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -C /package -cf /tmp/verdict.tar oss-verdict LICENSE
gzip -n -c /tmp/verdict.tar > /out/verdict-linux-amd64.tar.gz
"""])
            .directory("/out")
        )
