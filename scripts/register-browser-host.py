#!/usr/bin/env python3
"""Register a built BodoDownload desktop executable for the current Chrome user."""

import argparse
import json
import os
from pathlib import Path
import sys
import tempfile


HOST_NAME = "com.bybodo.bododownload"
ALLOWED_ORIGIN = "chrome-extension://gjjjikammdocmkfdbahglcnoidlbfbbb/"
CHROME_REGISTRY_KEY = rf"Software\Google\Chrome\NativeMessagingHosts\{HOST_NAME}"


def manifest_location() -> Path:
    if sys.platform == "darwin":
        root = Path.home() / "Library" / "Application Support" / "Google" / "Chrome"
    elif sys.platform == "win32":
        root = Path(os.environ["LOCALAPPDATA"]) / "BodoDownload"
    elif sys.platform.startswith("linux"):
        root = Path(os.environ.get("XDG_CONFIG_HOME", Path.home() / ".config")) / "google-chrome"
    else:
        raise ValueError(f"Chrome native messaging registration is unsupported on {sys.platform}")
    return (root / "NativeMessagingHosts" / f"{HOST_NAME}.json").resolve()


def write_manifest(destination: Path, text: str) -> None:
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(
        mode="w", encoding="utf-8", dir=destination.parent, delete=False
    ) as stream:
        temporary_path = Path(stream.name)
        try:
            stream.write(text)
            stream.close()
            temporary_path.replace(destination)
        finally:
            temporary_path.unlink(missing_ok=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "executable",
        type=Path,
        help="path to the executable itself, including Contents/MacOS/bododownload on macOS",
    )
    parser.add_argument("--dry-run", action="store_true", help="show the registration without writing it")
    args = parser.parse_args()
    try:
        executable = args.executable.expanduser().resolve(strict=True)
        if not executable.is_file() or not os.access(executable, os.X_OK):
            raise ValueError("the supplied path must point to an executable file")
        if sys.platform == "win32" and executable.suffix.lower() != ".exe":
            raise ValueError("the supplied path must point to a Windows .exe file")
        destination = manifest_location()
        manifest = json.dumps(
            {
                "name": HOST_NAME,
                "description": "BodoDownload browser handoff",
                "path": str(executable),
                "type": "stdio",
                "allowed_origins": [ALLOWED_ORIGIN],
            },
            indent=2,
        ) + "\n"
        if args.dry_run:
            print(destination)
            if sys.platform == "win32":
                print(rf"HKCU\{CHROME_REGISTRY_KEY}")
            print(manifest, end="")
            return
        write_manifest(destination, manifest)
        if sys.platform == "win32":
            import winreg

            with winreg.CreateKey(winreg.HKEY_CURRENT_USER, CHROME_REGISTRY_KEY) as key:
                winreg.SetValueEx(key, "", 0, winreg.REG_SZ, str(destination))
        print(f"Registered {HOST_NAME} for Chrome using {destination}")
    except (OSError, ValueError, KeyError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
