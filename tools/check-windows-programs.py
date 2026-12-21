#!/usr/bin/env python3
"""check-windows-programs — fail if a Windows program needs a runtime that Windows lacks.

    python tools/check-windows-programs.py target/release/zipflight-app.exe target/release/zf.exe

Lists the libraries (DLLs) each program asks Windows for when it starts, and fails when one of
them is not part of Windows itself: the Visual C++ runtime (VCRUNTIME140.dll, MSVCP140.dll, ...)
or the MinGW runtime (libwinpthread-1.dll, libgcc_s_seh-1.dll, libstdc++-6.dll). A program that
needs one of these starts on the machine it was built on and on most others, and stops with
"... was not found" on a fresh Windows.

Reads the import tables of the file itself, so it runs on any system and needs nothing but
Python. Used by the release pipeline after the Windows build.
"""
from __future__ import annotations

import re
import struct
import sys
from pathlib import Path

# Not part of Windows: must be linked into the program, not asked for.
NOT_IN_WINDOWS = re.compile(
    r"^(vcruntime\d+(_\d+)?d?|msvcp\d+(_\d+)?d?|vcomp\d+|concrt\d+|ucrtbased|msvcr\d+d?"
    r"|libwinpthread-\d+|libgcc_s_[a-z0-9]+-\d+|libstdc\+\+-\d+|libssp-\d+)\.dll$",
    re.IGNORECASE,
)


def imports(path: Path) -> list[str]:
    """The DLLs named in the import and delay-import tables of a PE file."""
    data = path.read_bytes()
    if data[:2] != b"MZ":
        raise ValueError("not a Windows program")
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe:pe + 4] != b"PE\0\0":
        raise ValueError("not a Windows program")
    sections_count, optional_size = struct.unpack_from("<H", data, pe + 6)[0], struct.unpack_from("<H", data, pe + 20)[0]
    optional = pe + 24
    magic = struct.unpack_from("<H", data, optional)[0]
    # The data directories follow the fixed part, which is longer in 64-bit programs.
    directories = optional + (112 if magic == 0x20B else 96)
    count = struct.unpack_from("<I", data, directories - 4)[0]
    sections = []
    table = optional + optional_size
    for i in range(sections_count):
        virtual_size, virtual_address, raw_size, raw_offset = struct.unpack_from("<IIII", data, table + 40 * i + 8)
        sections.append((virtual_address, max(virtual_size, raw_size), raw_offset))

    def offset(rva: int) -> int | None:
        for address, size, raw in sections:
            if address <= rva < address + size:
                return rva - address + raw
        return None

    def text(rva: int) -> str:
        at = offset(rva)
        if at is None:
            return ""
        return data[at:data.index(b"\0", at)].decode("ascii", "replace")

    def directory(index: int) -> int | None:
        if index >= count:
            return None
        rva = struct.unpack_from("<I", data, directories + 8 * index)[0]
        return offset(rva) if rva else None

    names: list[str] = []
    # Import table: entries of 20 bytes, the name's address in the fourth field.
    at = directory(1)
    while at is not None:
        entry = struct.unpack_from("<IIIII", data, at)
        if not any(entry):
            break
        names.append(text(entry[3]))
        at += 20
    # Delay-import table: entries of 32 bytes, the name's address in the second field.
    at = directory(13)
    while at is not None:
        entry = struct.unpack_from("<IIIIIIII", data, at)
        if not any(entry):
            break
        names.append(text(entry[1]))
        at += 32
    return sorted({n for n in names if n}, key=str.lower)


def main() -> None:
    paths = [Path(p) for p in sys.argv[1:]]
    if not paths:
        sys.exit(__doc__)
    bad = False
    for path in paths:
        try:
            names = imports(path)
        except (OSError, ValueError, struct.error) as err:
            print(f"{path}: cannot be read as a Windows program ({err})")
            bad = True
            continue
        missing = [n for n in names if NOT_IN_WINDOWS.match(n)]
        print(f"{path}: {len(names)} libraries: {', '.join(names)}")
        if missing:
            bad = True
            print(f"  NOT part of Windows: {', '.join(missing)}")
    if bad:
        sys.exit("A program needs a runtime that a fresh Windows does not have. See .cargo/config.toml.")
    print("ok: every program needs only what Windows has")


if __name__ == "__main__":
    main()
