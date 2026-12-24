# Keep top-level flat (no helper functions): v3 executor.py calls `exec(code)` inside
# `def dank_tool_installer()`, where imports/vars live in function locals, not globals.
import hashlib
import os
import subprocess
import sys
import urllib.parse
import webbrowser

import requests
from colorama import Fore, Style
from dankware import clr, cls, red, rm_line

green_bright = Style.BRIGHT + Fore.GREEN
session = requests.Session()
REPO = "SirDank/dank.tool"
MAX_SUMS_BYTES = 1 * 1024 * 1024
MAX_SETUP_BYTES = 150 * 1024 * 1024
DANK_TOOL_VERSION = os.environ.get("DANK_TOOL_VERSION", "3.2.9")

HEADERS = {
    "User-Agent": f"dank-tool-updater/{DANK_TOOL_VERSION}",
    "Accept": "application/vnd.github.v3+json",
}

# Fetch latest GitHub Release (setup .exe + SHA256SUMS.txt)
try:
    rel = session.get(
        f"https://api.github.com/repos/{REPO}/releases/latest",
        headers=HEADERS,
        timeout=10,
    )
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
setup_asset = None
sums_asset = None
for a in assets:
    name = a.get("name", "")
    if setup_asset is None and name.endswith(".exe") and "setup" in name.lower():
        setup_asset = a
    elif name == "SHA256SUMS.txt":
        sums_asset = a
if not setup_asset or not sums_asset:
    sys.exit("Latest release is missing setup .exe or SHA256SUMS.txt!")

raw_name = setup_asset["name"]
installer_name = os.path.basename(raw_name)
if (
    not installer_name
    or installer_name != raw_name
    or ".." in installer_name
    or "/" in raw_name
    or "\\" in raw_name
    or not installer_name.lower().endswith(".exe")
):
    sys.exit(f"Unsafe installer asset name: {raw_name}")

setup_url = setup_asset["browser_download_url"]
sums_url = sums_asset["browser_download_url"]
for _url in (setup_url, sums_url):
    _parsed = urllib.parse.urlparse(_url)
    if _parsed.scheme != "https" or not _parsed.netloc:
        sys.exit(f"Refusing non-HTTPS download URL: {_url}")

try:
    os.chdir(os.path.join(os.environ["USERPROFILE"], "Downloads"))
except Exception:
    try:
        os.chdir(os.environ["TEMP"])
    except Exception:
        pass

print(clr(f"\n  - Downloading {installer_name}..."))
while True:
    try:
        with session.get(setup_url, timeout=120, allow_redirects=True, stream=True) as resp:
            resp.raise_for_status()
            _p = urllib.parse.urlparse(resp.url)
            if _p.scheme != "https" or not _p.netloc:
                raise ValueError(f"Redirected to non-HTTPS URL: {resp.url}")
            chunks = []
            total = 0
            for chunk in resp.iter_content(chunk_size=65536):
                if not chunk:
                    continue
                total += len(chunk)
                if total > MAX_SETUP_BYTES:
                    raise ValueError(f"Download exceeded {MAX_SETUP_BYTES}-byte limit")
                chunks.append(chunk)
            data = b"".join(chunks)

        with session.get(sums_url, timeout=30, allow_redirects=True, stream=True) as resp:
            resp.raise_for_status()
            _p = urllib.parse.urlparse(resp.url)
            if _p.scheme != "https" or not _p.netloc:
                raise ValueError(f"Redirected to non-HTTPS URL: {resp.url}")
            chunks = []
            total = 0
            for chunk in resp.iter_content(chunk_size=65536):
                if not chunk:
                    continue
                total += len(chunk)
                if total > MAX_SUMS_BYTES:
                    raise ValueError(f"Download exceeded {MAX_SUMS_BYTES}-byte limit")
                chunks.append(chunk)
            sums_text = b"".join(chunks).decode("ascii", errors="strict")
        break
    except Exception as exc:
        input(clr(f"\n  > Failed to download! {exc} | Press [ENTER] to try again... ", 2))
        rm_line()
        rm_line()

expected = None
for line in sums_text.splitlines():
    parts = line.strip().split()
    if len(parts) >= 2 and parts[1].lstrip("*") == installer_name:
        cand = parts[0].lower()
        if len(cand) == 64 and all(c in "0123456789abcdef" for c in cand):
            expected = cand
        break

actual = hashlib.sha256(data).hexdigest().lower()
if not expected or actual != expected:
    cls()
    input(
        clr(
            f"\n  - SHA-256 verification failed for {installer_name}!\n"
            f"  - Expected: {expected}\n"
            f"  - Actual:   {actual}\n\n"
            "  > Press [ENTER] to EXIT... ",
            2,
        )
    )
    sys.exit("SHA-256 mismatch!")

save_dirs = []
for _d in (
    os.path.join(os.environ.get("USERPROFILE", ""), "Downloads"),
    os.environ.get("TEMP", ""),
    os.getcwd(),
):
    if _d and os.path.isdir(_d) and _d not in save_dirs:
        save_dirs.append(_d)

installer_path = None
last_save_err = None
for _d in save_dirs:
    _cand = os.path.join(_d, installer_name)
    try:
        with open(_cand, "wb") as f:
            f.write(data)
        installer_path = _cand
        break
    except Exception as exc:
        last_save_err = f"{_cand}: {exc}"

if not installer_path:
    cls()
    if input(clr(f"\n  - Failed to save file ({last_save_err})! Open [{setup_url}] in browser? [y/n]: ") + red) == "y":
        webbrowser.open(setup_url)
    sys.exit("Failed to save installer!")

print(clr(f"\n  - Launching {tag} installer (dank-tool)..."))
# os.startfile delegates to Windows Shell (outside dank.tool.exe's process tree, handles UAC).
os.startfile(installer_path)
# Kill legacy v3 process name (no /t!) so Inno Setup can replace {app}\dank.tool.exe -> dank-tool.exe cleanly.
subprocess.run(["taskkill", "/f", "/im", "dank.tool.exe"], check=False)
