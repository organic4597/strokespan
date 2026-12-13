"""Add the Info.plist keys Windows IPA Builder does not emit.

The builder writes a minimal Info.plist (bundle identity, device family,
portrait-only orientations). This app needs local-network permission, all
orientations, and local networking allowed under App Transport Security.

Rewrites the .ipa in place. Safe after `ldid -S`: ad-hoc fakesigning does not
hash resources, and TrollStore/LiveContainer do not verify the signature.

Usage: py -3 patch_ipa.py <path-to-ipa>
"""

import pathlib
import plistlib
import sys
import zipfile

LOCAL_NETWORK_REASON = (
    "StrokeSpan uses your local network to receive your desktop screen and send pen input."
)

ALL_ORIENTATIONS = [
    "UIInterfaceOrientationPortrait",
    "UIInterfaceOrientationPortraitUpsideDown",
    "UIInterfaceOrientationLandscapeLeft",
    "UIInterfaceOrientationLandscapeRight",
]

ADDITIONS = {
    "CFBundleDisplayName": "StrokeSpan",
    "CFBundleIcons~ipad": {
        "CFBundlePrimaryIcon": {
            "CFBundleIconFiles": ["AppIcon76x76", "AppIcon83.5x83.5"],
        },
    },
    "NSLocalNetworkUsageDescription": LOCAL_NETWORK_REASON,
    "NSMicrophoneUsageDescription": plistlib.loads(
        (pathlib.Path(__file__).parent / "PencilDisplay" / "Info.plist").read_bytes()
    )["NSMicrophoneUsageDescription"],
    "NSAppTransportSecurity": {"NSAllowsLocalNetworking": True},
    "UIApplicationSceneManifest": {"UIApplicationSupportsMultipleScenes": False},
    "UISupportedInterfaceOrientations": ALL_ORIENTATIONS,
    "UISupportedInterfaceOrientations~ipad": ALL_ORIENTATIONS,
    "CFBundleSupportedPlatforms": ["iPhoneOS"],
}


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__.strip())
        return 2

    ipa = pathlib.Path(sys.argv[1])
    with zipfile.ZipFile(ipa) as source:
        entries = [(info, source.read(info.filename)) for info in source.infolist()]

    patched = 0
    output = []
    app_path = ""
    for info, data in entries:
        parts = pathlib.PurePosixPath(info.filename).parts
        if len(parts) == 3 and parts[0] == "Payload" and parts[2] == "Info.plist":
            plist = plistlib.loads(data)
            plist.update(ADDITIONS)
            data = plistlib.dumps(plist, fmt=plistlib.FMT_XML)
            app_path = "/".join(parts[:2])
            patched += 1
        output.append((info, data))

    if patched != 1:
        print(f"expected exactly one app Info.plist, found {patched}")
        return 1

    temporary = ipa.with_suffix(".ipa.tmp")
    with zipfile.ZipFile(temporary, "w", zipfile.ZIP_DEFLATED) as target:
        for info, data in output:
            target.writestr(info.filename, data)
        icon_directory = pathlib.Path(__file__).with_name("icons")
        for name in ("AppIcon76x76@2x.png", "AppIcon83.5x83.5@2x.png"):
            target.write(icon_directory / name, f"{app_path}/{name}")
    temporary.replace(ipa)

    with zipfile.ZipFile(ipa) as check:
        names = check.namelist()
        app_info = next(name for name in names if name.endswith(".app/Info.plist"))
        plist = plistlib.loads(check.read(app_info))
        binary = f"{app_path}/{plist['CFBundleExecutable']}"
        size = check.getinfo(binary).file_size

    print(f"patched {app_info}")
    for key in ADDITIONS:
        print(f"  {key} = {plist[key]!r}")
    print(f"binary {binary} ({size} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
