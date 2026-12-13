"""Validate a beta or stable package against the checked-out sources."""
import os
import pathlib
import plistlib
import re
import sys
import tarfile
import zipfile

root = pathlib.Path(sys.argv[1])
with tarfile.open(root / 'strokespan-center-linux-x64.tar.gz') as tar:
    assert tar.getmember('strokespan-center').size > 0
with zipfile.ZipFile(root / 'strokespan-windows-x64.zip') as win:
    assert win.testzip() is None and win.getinfo('pencil-display.exe').file_size > 0
assert (root / 'strokespan-macos-arm64.dmg').stat().st_size > 0
with zipfile.ZipFile(root / 'StrokeSpan-iPad.ipa') as ipa:
    assert ipa.testzip() is None
    app = 'Payload/PencilDisplay.app/'
    info = plistlib.loads(ipa.read(app + 'Info.plist'))
    assert ipa.getinfo(app + info['CFBundleExecutable']).file_size > 0
    assert info['CFBundleIdentifier'] == 'dev.pencildisplay.ios'
    source = plistlib.loads(pathlib.Path('ipad/PencilDisplay/Info.plist').read_bytes())
    for key in ['CFBundleVersion', 'CFBundleShortVersionString']:
        assert info[key] == source[key], key
version, build = info['CFBundleShortVersionString'], int(info['CFBundleVersion'])
tag = os.environ.get('RELEASE_TAG', os.environ.get('GITHUB_REF', '').removeprefix('refs/tags/'))
if tag.startswith('v'):
    assert tag.split('-')[0] == 'v' + version, tag
rust = pathlib.Path('src/usb_auth.rs').read_text()
swift = pathlib.Path('ipad/PencilDisplay/USBPairingProtocol.swift').read_text()
protocol = int(re.search(r'PROTOCOL_VERSION: u8 = (\d+)', rust)[1])
assert protocol == int(re.search(r'protocolVersion: UInt8 = (\d+)', swift)[1])
print(f'iPad {version} ({build}) · USB V{protocol}')
