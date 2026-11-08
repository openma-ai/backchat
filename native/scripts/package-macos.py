#!/usr/bin/env python3
"""Assemble a self-contained, ad-hoc-signed application from locked Rust builds."""
import argparse
import json
import hashlib
import os
import plistlib
from pathlib import Path
import shutil
import subprocess

parser = argparse.ArgumentParser()
parser.add_argument('--desktop', type=Path, required=True)
parser.add_argument('--browser', type=Path, required=True)
parser.add_argument('--cli', type=Path, required=True)
parser.add_argument('--update-helper', type=Path, help='Defaults to backchat-update-helper beside the desktop release binary')
parser.add_argument('--cef', type=Path, required=True)
parser.add_argument('--output', type=Path, required=True)
args = parser.parse_args()
args.update_helper = args.update_helper or args.desktop.parent / 'backchat-update-helper'
native = Path(__file__).resolve().parents[1]
for executable in [args.desktop, args.browser, args.cli, args.update_helper]:
    if not executable.is_file():
        parser.error(f'Missing executable: {executable}')
if args.output.exists():
    parser.error('Output already exists; select a new path to preserve the previous build.')
archive = json.loads((args.cef / 'archive.json').read_text())
expected = 'cef_binary_148.0.10+g7ee53f5+chromium-148.0.7778.218_macosarm64_minimal.tar.bz2'
if archive.get('name') != expected:
    parser.error(f'Expected pinned CEF archive {expected}; found {archive.get("name")}')
contents = args.output / 'Contents'
(contents / 'MacOS' / 'bin').mkdir(parents=True)
(contents / 'Resources').mkdir()
(contents / 'Frameworks').mkdir()
desktop_path = contents / 'MacOS' / 'Backchat'
cli_path = contents / 'MacOS' / 'bin' / 'backchat'
update_helper_path = contents / 'MacOS' / 'bin' / 'backchat-update-helper'
# macOS normally uses a case-insensitive filesystem: Backchat/backchat
# cannot be siblings. Keep the CLI in a separate directory and verify copies.
if str(desktop_path).casefold() == str(cli_path).casefold():
    parser.error('Desktop and CLI destinations collide on a case-insensitive filesystem.')
shutil.copy2(args.desktop, desktop_path)
shutil.copy2(args.cli, cli_path)
shutil.copy2(args.update_helper, update_helper_path)
if os.path.samefile(desktop_path, cli_path):
    parser.error('Desktop and CLI destinations refer to the same file.')
def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()
for source, destination in [(args.desktop, desktop_path), (args.cli, cli_path), (args.update_helper, update_helper_path)]:
    if sha256(source) != sha256(destination):
        parser.error(f'Packaged executable does not match release input: {destination}')
if sha256(desktop_path) == sha256(cli_path):
    parser.error('Desktop and CLI contain the same executable.')
for executable in [cli_path, update_helper_path]:
    subprocess.run(['codesign', '--force', '--sign', '-', str(executable)], check=True)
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
(contents / 'Resources' / 'update-metadata.json').write_text(json.dumps({'channel':'dev','build':0,'signed':False,'commit':subprocess.check_output(['git','rev-parse','HEAD'],cwd=native,text=True).strip()},indent=2)+'\n')
# Framework and nested helper signatures must precede the containing applications.
helper = contents / 'Frameworks' / 'BackchatBrowser.app'
framework = helper / 'Contents' / 'Frameworks' / 'Chromium Embedded Framework.framework'
for path in [framework, helper, args.output]:
    subprocess.run(['codesign', '--force', '--sign', '-', str(path)], check=True)
subprocess.run(['codesign', '--verify', '--deep', '--strict', str(args.output)], check=True)
manifest = {'version': '0.0.20', 'architecture': 'arm64', 'cef': archive,
            'gpui': '0.2.2 (vendored patches)', 'testHooksEnabledByDefault': False,
            'sourceCommit': subprocess.check_output(['git','rev-parse','HEAD'],cwd=native,text=True).strip(),
            'executablePaths': {'desktop':'Contents/MacOS/Backchat','browser':'Contents/Frameworks/BackchatBrowser.app/Contents/MacOS/BackchatBrowser','cli':'Contents/MacOS/bin/backchat','updater':'Contents/MacOS/bin/backchat-update-helper'},
            'executableHashScope':'release inputs verified immediately after copying, before ad-hoc signing',
            'executables': {name:hashlib.sha256(path.read_bytes()).hexdigest() for name,path in [('desktop',args.desktop),('browser',args.browser),('cli',args.cli),('updater',args.update_helper)]}}
(contents / 'Resources' / 'build-manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
# The final manifest is a sealed resource as well.
subprocess.run(['codesign', '--force', '--sign', '-', str(args.output)], check=True)
subprocess.run(['codesign', '--verify', '--deep', '--strict', str(args.output)], check=True)
if os.path.samefile(desktop_path, cli_path) or sha256(desktop_path) == sha256(cli_path):
    parser.error('Desktop/CLI separation was lost during packaging.')
print(args.output.resolve())
