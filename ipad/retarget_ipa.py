"""Lower an .ipa's minimum iOS version below what the toolchain can compile for.

Swift for Windows cannot link below iOS 16.0: the compiler emits force-load
references to Xcode-only compatibility libraries, and the link fails. The code
itself only needs iOS 15 APIs, so the built binary is fine on 15.x; what blocks
it is the declared minimum in two places:

  * LC_BUILD_VERSION (minos) in the Mach-O, which dyld checks
  * MinimumOSVersion in Info.plist, which the installer checks

This rewrites both and re-signs with ldid, because changing load commands
invalidates the ad-hoc signature (and dyld does verify page hashes against the
CodeDirectory).

Usage: py -3 retarget_ipa.py <ipa> --min-os 15.0 --ldid <ldid.exe>
"""

import argparse
import pathlib
import plistlib
import shutil
import struct
import subprocess
import sys
import tempfile
import zipfile

LC_BUILD_VERSION = 0x32
LC_VERSION_MIN_IPHONEOS = 0x25


def pack_version(text: str) -> int:
    parts = [int(p) for p in text.split(".")]
    while len(parts) < 3:
        parts.append(0)
    return (parts[0] << 16) | (parts[1] << 8) | parts[2]


def unpack_version(value: int) -> str:
    return f"{value >> 16}.{(value >> 8) & 0xFF}.{value & 0xFF}"


def retarget_binary(data: bytearray, min_os: int) -> list[str]:
    """Rewrite platform minimum versions in place; return descriptions."""
    magic, _, _, _, ncmds = struct.unpack_from("<IiiII", data, 0)
    if magic != 0xFEEDFACF:
        raise SystemExit(f"not a 64-bit Mach-O (magic {magic:#x})")

    changes = []
    offset = 32
    for _ in range(ncmds):
        cmd, size = struct.unpack_from("<II", data, offset)
        if cmd == LC_BUILD_VERSION:
            current = struct.unpack_from("<I", data, offset + 12)[0]
            if current > min_os:
                struct.pack_into("<I", data, offset + 12, min_os)
                changes.append(f"LC_BUILD_VERSION minos {unpack_version(current)} -> {unpack_version(min_os)}")
        elif cmd == LC_VERSION_MIN_IPHONEOS:
            current = struct.unpack_from("<I", data, offset + 8)[0]
            if current > min_os:
                struct.pack_into("<I", data, offset + 8, min_os)
                changes.append(f"LC_VERSION_MIN_IPHONEOS {unpack_version(current)} -> {unpack_version(min_os)}")
        if size < 8:
            raise SystemExit(f"implausible load command size {size}")
        offset += size
    return changes


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("ipa", type=pathlib.Path)
    parser.add_argument("--min-os", required=True)
    parser.add_argument("--ldid", required=True, type=pathlib.Path)
    args = parser.parse_args()

    min_os = pack_version(args.min_os)
    ipa = args.ipa
    with zipfile.ZipFile(ipa) as source:
        entries = [(info.filename, source.read(info.filename)) for info in source.infolist()]

    app_prefix = next(name for name, _ in entries if name.endswith(".app/Info.plist")).rsplit("/", 1)[0] + "/"
    plist_entry = next(data for name, data in entries if name == app_prefix + "Info.plist")
    binary_name = plistlib.loads(plist_entry)["CFBundleExecutable"]
    executable = app_prefix + binary_name

    staging = pathlib.Path(tempfile.mkdtemp(prefix="retarget-"))
    try:
        app_dir = staging / "Payload" / executable.rsplit("/", 2)[1]
        app_dir.mkdir(parents=True)
        binary_data = bytearray(next(data for name, data in entries if name == executable))
        changes = retarget_binary(binary_data, min_os)
        (app_dir / binary_name).write_bytes(binary_data)

        sign = subprocess.run(
            [str(args.ldid), "-S", binary_name], cwd=app_dir, capture_output=True, text=True
        )
        if sign.returncode != 0:
            print(sign.stdout, sign.stderr)
            raise SystemExit("ldid failed")
        signed = (app_dir / binary_name).read_bytes()

        repacked = []
        for name, data in entries:
            if name == executable:
                data = signed
            elif name == app_prefix + "Info.plist":
                plist = plistlib.loads(data)
                plist["MinimumOSVersion"] = args.min_os
                data = plistlib.dumps(plist, fmt=plistlib.FMT_XML)
            repacked.append((name, data))

        temporary = ipa.with_suffix(".ipa.tmp")
        with zipfile.ZipFile(temporary, "w", zipfile.ZIP_DEFLATED) as target:
            for name, data in repacked:
                target.writestr(name, data)
        temporary.replace(ipa)
    finally:
        shutil.rmtree(staging, ignore_errors=True)

    if not changes:
        print(f"nothing to do: binary already targets {args.min_os} or lower")
    for change in changes:
        print(f"  {change}")
    print(f"  Info.plist MinimumOSVersion -> {args.min_os}")
    print(f"  re-signed {binary_name} with ldid")
    return 0


if __name__ == "__main__":
    sys.exit(main())
