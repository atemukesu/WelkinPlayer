#!/usr/bin/env python3
"""Package each theme folder in this directory into a distributable .zip.

A theme folder must contain theme.json (and optionally theme.css). The zip
stores those files at its root so Welkin can install it directly.

Usage:
    python3 example/themes/package.py
"""

from __future__ import annotations

import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
# Fixed timestamp keeps generated archives reproducible between builds.
FIXED_DATE = (2026, 1, 1, 0, 0, 0)


def build(theme_dir: Path) -> Path:
    manifest = theme_dir / "theme.json"
    if not manifest.is_file():
        raise SystemExit(f"missing theme.json: {theme_dir}")

    output = ROOT / f"{theme_dir.name}.zip"
    with zipfile.ZipFile(output, "w", zipfile.ZIP_DEFLATED) as archive:
        for path in sorted(theme_dir.rglob("*")):
            if not path.is_file():
                continue
            relative = path.relative_to(theme_dir).as_posix()
            info = zipfile.ZipInfo(relative, date_time=FIXED_DATE)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            archive.writestr(info, path.read_bytes())
    return output


def main() -> None:
    for theme_dir in sorted(path for path in ROOT.iterdir() if path.is_dir()):
        if (theme_dir / "theme.json").is_file():
            print(f"built {build(theme_dir)}")


if __name__ == "__main__":
    main()
