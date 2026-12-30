"""実行ファイルに添えるライセンス文を集める。足りないものがあれば止まる。

使い方: python tools/third_party_licenses.py 出力先フォルダー
先に app フォルダーで npm ci を済ませておくこと。
"""

import json
import pathlib
import shutil
import subprocess
import sys

TARGET = "x86_64-pc-windows-msvc"
ROOT = pathlib.Path(__file__).parent
# 画面に含まれるJavaScript。ほかのnpmパッケージはビルドにだけ使い、配布物には入らない
SCRIPTS = ["svelte", "@tauri-apps/api"]
# 配布物に本文がないライブラリと、代わりに本文を使える同じライセンスのライブラリ
SAME_TEXT = {
    "alloc-stdlib": "alloc-no-stdlib",  # 同じリポジトリ、同じ作者
    "selectors": "cssparser",  # MPL-2.0の本文は共通
}
# 配布物に、本文も著作権者の行もないもの
NO_COPYRIGHT_LINE = ["webview2-com", "webview2-com-macros", "webview2-com-sys"]


def output(*command):
    return subprocess.run(command, check=True, capture_output=True, encoding="utf-8").stdout


def license_files(folder):
    names = ("LICEN", "COPYING", "NOTICE", "UNLICENSE")
    return sorted(f for f in folder.iterdir() if f.is_file() and f.name.upper().startswith(names))


def section(name, version, license_name, files, *notes):
    lines = ["=" * 78, f"{name} {version}", f"License: {license_name}", *filter(None, notes), ""]
    for file in files:
        lines += [f"--- {file.name} ---", file.read_text("utf-8-sig", "replace"), ""]
    return "\n".join(lines)


def crate_section(package, folders):
    name, version = package["name"], package["version"]
    license_name = package["license"] or ""
    files = license_files(folders[name, version])
    notes = [package["repository"]]
    if "MPL-2.0" in license_name:
        # MPL-2.0は、ソースコードの入手先を知らせることを求めている
        notes.append(f"改変していないソースコードの入手先: https://crates.io/crates/{name}/{version}")
    if not files and name in SAME_TEXT:
        files = next(license_files(f) for (n, _), f in folders.items() if n == SAME_TEXT[name])
        notes.append(f"(配布物に本文がないため、同じライセンスの {SAME_TEXT[name]} の本文を添付)")
    elif not files and "Apache-2.0" in license_name:
        apache = (f for folder in folders.values() for f in license_files(folder))
        files = [next(f for f in apache if "APACHE" in f.name.upper())]
        notes.append("(配布物に本文がないため、Apache-2.0を選び、その本文を添付)")
    elif not files and name in NO_COPYRIGHT_LINE and license_name == "MIT":
        files = [ROOT / "licenses" / "MIT.txt"]
        notes.append("(配布物に本文も著作権者の表示もないため、MITの標準文を添付。著作権者は上のリポジトリを参照)")
    if not files:
        sys.exit(f"ライセンス文が見つかりません: {name} ({license_name})")
    return section(name, version, license_name, files, *notes)


def main():
    destination = pathlib.Path(sys.argv[1])
    destination.mkdir(parents=True, exist_ok=True)
    metadata = json.loads(
        output("cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", TARGET)
    )
    packages = sorted((p for p in metadata["packages"] if p["source"]), key=lambda p: p["name"])
    folders = {
        (p["name"], p["version"]): pathlib.Path(p["manifest_path"]).parent for p in packages
    }

    sections = ["この実行ファイルに含まれる、または作成に使ったライブラリのライセンス\n"]
    sections += [crate_section(package, folders) for package in packages]
    sections.append(
        section(
            "Microsoft WebView2 SDK (WebView2Loader)",
            "",
            "BSD-3-Clause",
            sorted((ROOT / "licenses").glob("WebView2-SDK-*.txt")),
            "https://www.nuget.org/packages/Microsoft.Web.WebView2",
        )
    )
    for name in SCRIPTS:
        folder = pathlib.Path("app/node_modules") / name
        package = json.loads((folder / "package.json").read_text("utf-8"))
        files = license_files(folder)
        if not files:
            sys.exit(f"ライセンス文が見つかりません: {name}")
        sections.append(section(name, package["version"], package["license"], files))
    (destination / "THIRD-PARTY-LICENSES.txt").write_text("\n".join(sections), "utf-8")

    # Rustの標準ライブラリも実行ファイルに含まれる
    rust = pathlib.Path(output("rustc", "--print", "sysroot").strip()) / "share/doc/rust"
    shutil.copy(rust / "COPYRIGHT-library.html", destination / "RUST-STANDARD-LIBRARY-LICENSES.html")


main()
