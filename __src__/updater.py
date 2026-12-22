import hashlib
import os
import subprocess
import sys

import requests
from colorama import Fore, Style
from dankware import clr, cls, red, rm_line

green_bright = Style.BRIGHT + Fore.GREEN
session = requests.Session()
REPO = "SirDank/dank.tool"

try:
    DANK_TOOL_VERSION = os.environ["DANK_TOOL_VERSION"]
except KeyError:
    DANK_TOOL_VERSION = globals().get("current_version", "3.2.9")

HEADERS = {
    "User-Agent": f"dank-tool-updater/{DANK_TOOL_VERSION}",
    "Accept": "application/vnd.github.v3+json",
}

# Fetch latest GitHub Release (setup .exe + SHA256SUMS.txt)
try:
    rel = session.get(f"https://api.github.com/repos/{REPO}/releases/latest", headers=HEADERS, timeout=10)
    rel.raise_for_status()
    release = rel.json()
except Exception as exc:
    input(clr(f"\n  > Failed to check latest release: {exc} | Press [ENTER] to EXIT... ", 2))
    sys.exit("Failed to fetch release metadata!")

tag = release.get("tag_name", "v4.0.0")
body = release.get("body") or ""
if body:
    print(clr(f"\n  [ Release Notes — {tag} ]"))
    print(clr(f"\n{body}", colour_two=green_bright))

assets = release.get("assets", [])
setup_asset = next(
    (a for a in assets if a["name"].endswith(".exe") and "setup" in a["name"].lower()),
    None,
)
sums_asset = next((a for a in assets if a["name"] == "SHA256SUMS.txt"), None)
if not setup_asset or not sums_asset:
    sys.exit("Latest release is missing setup .exe or SHA256SUMS.txt!")

try:
    os.chdir(os.path.join(os.environ["USERPROFILE"], "Downloads"))
except Exception:
    try:
        os.chdir(os.environ["TEMP"])
    except Exception:
        os.chdir("C:\\")

installer_name = setup_asset["name"]
print(clr(f"\n  - Downloading {installer_name}..."))
while True:
    try:
        data = session.get(setup_asset["browser_download_url"], timeout=120, allow_redirects=True).content
        sums_text = session.get(sums_asset["browser_download_url"], timeout=30, allow_redirects=True).text
        break
    except Exception as exc:
        input(clr(f"\n  > Failed to download! {exc} | Press [ENTER] to try again... ", 2))
        rm_line()
        rm_line()

expected = None
for line in sums_text.splitlines():
    parts = line.strip().split()
    if len(parts) >= 2 and parts[1].lstrip("*") == installer_name:
        expected = parts[0].lower()
        break

actual = hashlib.sha256(data).hexdigest().lower()
if not expected or actual != expected:
    cls()
    input(clr(f"\n  - SHA-256 verification failed for {installer_name}!\n  - Expected: {expected}\n  - Actual:   {actual}\n\n  > Press [ENTER] to EXIT... ", 2))
    sys.exit("SHA-256 mismatch!")

try:
    with open(installer_name, "wb") as f:
        f.write(data)
except Exception:
    cls()
    if input(clr(f"\n  - Failed to save file! Open [{setup_asset['browser_download_url']}] in browser? [y/n]: ") + red) == "y":
        os.system(f"start {setup_asset['browser_download_url']}")
    sys.exit("Failed to save installer!")

try:
    input(clr(f"\n  > Press [ENTER] to install {tag} (dank-tool)... "))
except EOFError:
    pass

subprocess.Popen([os.path.abspath(installer_name)])
# Kill legacy v3 process name so Inno Setup can replace {app}\dank.tool.exe -> dank-tool.exe cleanly.
os.system("taskkill /f /t /im dank.tool.exe")
