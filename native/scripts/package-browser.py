#!/usr/bin/env python3
"""Package Chromium helper binaries; use --symlink only for development."""
import argparse,plistlib,shutil,subprocess
from pathlib import Path
p=argparse.ArgumentParser();p.add_argument('--binary',type=Path,required=True);p.add_argument('--cef',type=Path,required=True);p.add_argument('--output',type=Path,required=True);p.add_argument('--symlink',action='store_true');a=p.parse_args()
root=a.output/'Contents';(root/'MacOS').mkdir(parents=True,exist_ok=True);(root/'Frameworks').mkdir(exist_ok=True)
def plist(dest,name,identifier):
 with (dest/'Info.plist').open('wb') as f:plistlib.dump({'CFBundleName':name,'CFBundleDisplayName':name,'CFBundleExecutable':name,'CFBundleIdentifier':identifier,'CFBundleVersion':'0.0.20','CFBundlePackageType':'APPL','LSUIElement':True,'NSHighResolutionCapable':True},f)
shutil.copy2(a.binary,root/'MacOS/BackchatBrowser');plist(root,'BackchatBrowser','dev.openma.backchat.browser')
framework=root/'Frameworks/Chromium Embedded Framework.framework';original=a.cef/'Chromium Embedded Framework.framework'
if framework.is_symlink():framework.unlink()
if not framework.exists():
 if a.symlink:framework.symlink_to(original.resolve(),target_is_directory=True)
 else:shutil.copytree(original,framework,symlinks=True)
for suffix in ['', ' (Renderer)', ' (GPU)', ' (Plugin)']:
 name='BackchatBrowser Helper'+suffix;dest=root/'Frameworks'/f'{name}.app'/'Contents';(dest/'MacOS').mkdir(parents=True,exist_ok=True);shutil.copy2(a.binary,dest/'MacOS'/name);plist(dest,name,'dev.openma.backchat.browser.helper'+suffix.replace(' (','.').replace(')','').lower());subprocess.run(['codesign','--force','--sign','-',str(dest.parent)],check=True)
subprocess.run(['codesign','--force','--sign','-',str(root/'MacOS/BackchatBrowser')],check=True)
