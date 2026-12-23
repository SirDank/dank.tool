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

try:
    DANK_TOOL_VERSION = os.environ["DANK_TOOL_VERSION"]
except KeyError:
    DANK_TOOL_VERSION = globals().get("current_version", "3.2.9")

HEADERS = {
    "User-Agent": f"dank-tool-updater/{DANK_TOOL_VERSION}",
    "Accept": "application/vnd.github.v3+json",
}


def validate_https_url(url: str) -> str:
    parsed = urllib.parse.urlparse(url)
    if parsed.scheme != "https" or not parsed.netloc:
        raise ValueError(f"Refusing non-HTTPS download URL: {url}")
    return url


def sanitize_installer_name(raw_name: str) -> str:
    base = os.path.basename(raw_name)
    if (
        not base
        or base != raw_name
        or ".." in base
        or "/" in raw_name
        or "\\" in raw_name
        or not base.lower().endswith(".exe")
    ):
        raise ValueError(f"Unsafe installer asset name: {raw_name}")
    return base


def download_limited(url: str, max_bytes: int, timeout: int) -> bytes:
    validate_https_url(url)
    with session.get(url, timeout=timeout, allow_redirects=True, stream=True) as resp:
        resp.raise_for_status()
        validate_https_url(resp.url)
        chunks = []
        total = 0
        for chunk in resp.iter_content(chunk_size=65536):
            if not chunk:
                continue
            total += len(chunk)
            if total > max_bytes:
                raise ValueError(f"Download exceeded {max_bytes}-byte limit")
            chunks.append(chunk)
        return b"".join(chunks)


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
setup_asset = next(
    (a for a in assets if a["name"].endswith(".exe") and "setup" in a["name"].lower()),
    None,
)
sums_asset = next((a for a in assets if a["name"] == "SHA256SUMS.txt"), None)
if not setup_asset or not sums_asset:
    sys.exit("Latest release is missing setup .exe or SHA256SUMS.txt!")

try:
    installer_name = sanitize_installer_name(setup_asset["name"])
    setup_url = validate_https_url(setup_asset["browser_download_url"])
    sums_url = validate_https_url(sums_asset["browser_download_url"])
except ValueError as exc:
    sys.exit(str(exc))

try:
    os.chdir(os.path.join(os.environ["USERPROFILE"], "Downloads"))
except Exception:
    try:
        os.chdir(os.environ["TEMP"])
    except Exception:
        os.chdir("C:\\")

print(clr(f"\n  - Downloading {installer_name}..."))
while True:
    try:
        data = download_limited(setup_url, MAX_SETUP_BYTES, timeout=120)
        sums_text = download_limited(sums_url, MAX_SUMS_BYTES, timeout=30).decode("ascii", errors="strict")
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

try:
    with open(installer_name, "wb") as f:
        f.write(data)
except Exception:
    cls()
    if input(clr(f"\n  - Failed to save file! Open [{setup_url}] in browser? [y/n]: ") + red) == "y":
        webbrowser.open(setup_url)
    sys.exit("Failed to save installer!")

try:
    input(clr(f"\n  > Press [ENTER] to install {tag} (dank-tool)... "))
except EOFError:
    pass

subprocess.Popen([os.path.abspath(installer_name)])
# Kill legacy v3 process name so Inno Setup can replace {app}\dank.tool.exe -> dank-tool.exe cleanly.
subprocess.run(["taskkill", "/f", "/t", "/im", "dank.tool.exe"], check=False)
