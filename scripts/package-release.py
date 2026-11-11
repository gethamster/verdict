#!/usr/bin/env python3
"""Package built oss-verdict binaries with LICENSE, without rebuilding them.

    scripts/package-release.py --target aarch64-apple-darwin --output dist-native/verdict-darwin-arm64.tar.gz
    scripts/package-release.py --target x86_64-pc-windows-gnu --bin oss-verdict --bin oss-verdict-server \
        --output /output/verdict-windows-amd64.zip

The binaries (`--bin`, default `oss-verdict`) are read from $CARGO_TARGET_DIR
(default `target`)/TARGET/release. Every archive holds them under `bin/`, and
`LICENSE` beside it, as the Linux build's does: a .tar.gz with owner 0, mtime
0 and gzip without a name or time; a .zip with the `.exe` files. Packing the
same binaries again gives the same bytes.
"""
import argparse
import gzip
import os
from pathlib import Path
import tarfile
import zipfile

# The earliest time a zip entry can carry.
ZIP_EPOCH = (1980, 1, 1, 0, 0, 0)


def members(binaries):
    return [('bin/' + path.name, path, 0o755) for path in binaries] + [('LICENSE', Path('LICENSE'), 0o644)]


def write_tar_gz(entries, output):
    with output.open('wb') as raw:
        with gzip.GzipFile(fileobj=raw, mode='wb', filename='', mtime=0) as compressed:
            with tarfile.open(fileobj=compressed, mode='w', format=tarfile.GNU_FORMAT) as archive:
                for name, source, mode in entries:
                    info = tarfile.TarInfo(name)
                    info.size = source.stat().st_size
                    info.mode = mode
                    info.mtime = 0
                    info.uid = info.gid = 0
                    info.uname = info.gname = ''
                    with source.open('rb') as content:
                        archive.addfile(info, content)


def write_zip(entries, output):
    with zipfile.ZipFile(output, 'w') as archive:
        for name, source, mode in entries:
            info = zipfile.ZipInfo(name, date_time=ZIP_EPOCH)
            info.create_system = 3
            info.external_attr = (0o100000 | mode) << 16
            info.compress_type = zipfile.ZIP_DEFLATED
            archive.writestr(info, source.read_bytes())


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    parser.add_argument('--target', required=True, help='the Rust target triple the binary was built for')
    parser.add_argument('--bin', action='append', help='a binary to pack, in order (default: oss-verdict)')
    parser.add_argument('--output', type=Path, required=True, help='the archive to write: .tar.gz or .zip')
    args = parser.parse_args()
    windows = 'windows' in args.target
    release = Path(os.environ.get('CARGO_TARGET_DIR') or 'target') / args.target / 'release'
    binaries = [release / (name + ('.exe' if windows else '')) for name in args.bin or ['oss-verdict']]
    for binary in binaries:
        if not binary.is_file() or binary.is_symlink():
            raise SystemExit(f'no built binary at {binary}: run cargo build --release --target {args.target} first')
    entries = members(binaries)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    if args.output.name.endswith('.tar.gz') and not windows:
        write_tar_gz(entries, args.output)
    elif args.output.suffix == '.zip' and windows:
        write_zip(entries, args.output)
    else:
        raise SystemExit(f'{args.output.name}: a Windows build is packaged as .zip, any other as .tar.gz')
    print(f'packaged {args.output}')


if __name__ == '__main__':
    main()
