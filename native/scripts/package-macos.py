#!/usr/bin/env python3
"""Assemble a self-contained, ad-hoc-signed application from locked Rust builds."""
import argparse
import json
import os
import plistlib
from pathlib import Path
import shutil
import subprocess

parser = argparse.ArgumentParser()
parser.add_argument('--desktop', type=Path, required=True)
parser.add_argument('--browser', type=Path, required=True)
parser.add_argument('--cef', type=Path, required=True)
parser.add_argument('--output', type=Path, required=True)
args = parser.parse_args()
native = Path(__file__).resolve().parents[1]
for executable in [args.desktop, args.browser]:
    if not executable.is_file():
        parser.error(f'Missing executable: {executable}')
if args.output.exists():
    parser.error('Output already exists; select a new path to preserve the previous build.')
archive = json.loads((args.cef / 'archive.json').read_text())
expected = 'cef_binary_148.0.10+g7ee53f5+chromium-148.0.7778.218_macosarm64_minimal.tar.bz2'
if archive.get('name') != expected:
    parser.error(f'Expected pinned CEF archive {expected}; found {archive.get("name")}')
contents = args.output / 'Contents'
(contents / 'MacOS').mkdir(parents=True)
(contents / 'Resources').mkdir()
(contents / 'Frameworks').mkdir()
shutil.copy2(args.desktop, contents / 'MacOS' / 'Backchat')
shutil.copy2(native.parent / 'build' / 'icon.icns', contents / 'Resources' / 'icon.icns')
with (contents / 'Info.plist').open('wb') as stream:
    plistlib.dump({
        'CFBundleName': 'Backchat', 'CFBundleDisplayName': 'Backchat',
        'CFBundleExecutable': 'Backchat', 'CFBundleIdentifier': 'ai.openma.backchat.native',
        'CFBundlePackageType': 'APPL', 'CFBundleIconFile': 'icon.icns',
        'CFBundleShortVersionString': '0.0.20', 'CFBundleVersion': '0.0.20',
        'NSHighResolutionCapable': True, 'NSPrincipalClass': 'NSApplication',
        'LSMinimumSystemVersion': '12.0',
    }, stream)
subprocess.run([
    'python3', str(native / 'scripts' / 'package-browser.py'),
    '--binary', str(args.browser.resolve()), '--cef', str(args.cef.resolve()),
    '--output', str(contents / 'Frameworks' / 'BackchatBrowser.app'),
], check=True)
# Framework and nested helper signatures must precede the containing applications.
helper = contents / 'Frameworks' / 'BackchatBrowser.app'
framework = helper / 'Contents' / 'Frameworks' / 'Chromium Embedded Framework.framework'
for path in [framework, helper, args.output]:
    subprocess.run(['codesign', '--force', '--sign', '-', str(path)], check=True)
subprocess.run(['codesign', '--verify', '--deep', '--strict', str(args.output)], check=True)
manifest = {'version': '0.0.20', 'architecture': 'arm64', 'cef': archive,
            'gpui': '0.2.2 (vendored patches)', 'testHooksEnabledByDefault': False}
(contents / 'Resources' / 'build-manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
# The final manifest is a sealed resource as well.
subprocess.run(['codesign', '--force', '--sign', '-', str(args.output)], check=True)
print(args.output.resolve())
