"""実行ファイルに添えるライセンス文を集める。

使い方: python tools/third_party_licenses.py 出力先フォルダー
"""

import json
import pathlib
import shutil
import subprocess
import sys

TARGET = "x86_64-pc-windows-msvc"


def output(*command):
    return subprocess.run(command, check=True, capture_output=True, encoding="utf-8").stdout


def license_files(folder):
    names = ("LICEN", "COPYING", "NOTICE", "UNLICENSE")
    return sorted(f for f in folder.iterdir() if f.is_file() and f.name.upper().startswith(names))


def main():
    destination = pathlib.Path(sys.argv[1])
    destination.mkdir(parents=True, exist_ok=True)
    metadata = json.loads(
        output("cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", TARGET)
    )
    packages = sorted((p for p in metadata["packages"] if p["source"]), key=lambda p: p["name"])
    # Apache-2.0の本文はどのライブラリでも同じ。本文を同梱していないものに使う
    apache = next(
        f
        for p in packages
        for f in license_files(pathlib.Path(p["manifest_path"]).parent)
        if "APACHE" in f.name.upper()
    )

    sections = ["この実行ファイルに含まれる、または作成に使ったライブラリのライセンス\n"]
    for package in packages:
        files = license_files(pathlib.Path(package["manifest_path"]).parent)
        note = ""
        if not files:
            if "Apache-2.0" not in (package["license"] or ""):
                sys.exit(f"ライセンス文が見つかりません: {package['name']}")
            files = [apache]
            note = "\n(配布物に本文がないため、Apache-2.0を選び、その本文を添付)"
        sections.append(
            f"{'=' * 78}\n{package['name']} {package['version']}\n"
            f"License: {package['license']}\n{package['repository'] or ''}{note}\n"
        )
        sections += [f"--- {f.name} ---\n{f.read_text('utf-8', 'replace')}\n" for f in files]
    (destination / "THIRD-PARTY-LICENSES.txt").write_text("\n".join(sections), "utf-8")

    # Rustの標準ライブラリも実行ファイルに含まれる
    rust = pathlib.Path(output("rustc", "--print", "sysroot").strip()) / "share/doc/rust"
    shutil.copy(rust / "COPYRIGHT-library.html", destination / "RUST-STANDARD-LIBRARY-LICENSES.html")


main()
