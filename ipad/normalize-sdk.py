"""Convert CRLF line endings in a theos iOS SDK to LF.

`git archive` on Windows applies core.autocrlf, so setup-sdk.ps1 extracts the
SDK with CRLF. swiftc then fails with:

    Swift.swiftmodule/arm64-apple-ios.swiftinterface:1:1:
    error: error extracting version from module interface

because the interface-format-version line ends in \r. Headers and modulemaps
have the same problem for the module parser. Only text files are touched.

Usage: py -3 normalize-sdk.py <sdk-dir>
"""

import pathlib
import sys

TEXT_SUFFIXES = {
    ".swiftinterface", ".modulemap", ".apinotes", ".h", ".hh", ".hpp",
    ".tbd", ".plist", ".json", ".defs", ".txt", ".c", ".cc", ".cpp", ".inc",
}


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__.strip())
        return 2

    root = pathlib.Path(sys.argv[1])
    if not root.is_dir():
        print(f"not a directory: {root}")
        return 1

    scanned = changed = 0
    for path in root.rglob("*"):
        if not path.is_file() or path.suffix.lower() not in TEXT_SUFFIXES:
            continue
        scanned += 1
        data = path.read_bytes()
        if b"\r\n" in data:
            path.write_bytes(data.replace(b"\r\n", b"\n"))
            changed += 1

    print(f"normalized {changed} of {scanned} text files under {root}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
