#!/bin/sh
# Run from the repository root.
set -eu
test "$#" -eq 2
binary=$1
archive=$2
test -f "$binary"
test -x "$binary"
python3 - "$binary" "$archive" <<'PYTHON'
import gzip
import os
import sys
import tarfile
import tempfile

binary, archive = sys.argv[1:]
directory = os.path.dirname(os.path.abspath(archive))
with tempfile.NamedTemporaryFile(dir=directory, delete=False) as output:
    try:
        with gzip.GzipFile(filename="", mode="wb", fileobj=output, mtime=0) as compressed:
            with tarfile.open(mode="w|", fileobj=compressed, format=tarfile.USTAR_FORMAT) as tar:
                files = [
                    ("lauren", binary, 0o755),
                    ("LICENSE", "LICENSE", 0o644),
                    ("LICENSES/Astryx-MIT.txt", "LICENSES/Astryx-MIT.txt", 0o644),
                    ("ATTRIBUTION.md", "ATTRIBUTION.md", 0o644),
                    ("DEPENDENCY-LICENSES.txt", "DEPENDENCY-LICENSES.txt", 0o644),
                ]
                for name, path, mode in files:
                    with open(path, "rb") as source:
                        entry = tarfile.TarInfo(name)
                        entry.size = os.fstat(source.fileno()).st_size
                        entry.mode = mode
                        tar.addfile(entry, source)
        output.flush()
        os.fsync(output.fileno())
        os.replace(output.name, archive)
    finally:
        if os.path.exists(output.name):
            os.unlink(output.name)
PYTHON
