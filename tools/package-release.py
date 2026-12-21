#!/usr/bin/env python3
import argparse
import platform as host_platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import zipfile
from pathlib import Path

PRODUCTS = ("tuneux", "tuneux-fx", "tuneux-max")
PLATFORMS = (
    "linux-x86_64", "linux-arm64", "macos-x86_64", "macos-arm64",
    "windows-x86_64", "windows-arm64",
)
TARGETS = {
    "linux-x86_64": "x86_64-unknown-linux-gnu",
    "linux-arm64": "aarch64-unknown-linux-gnu",
    "macos-x86_64": "x86_64-apple-darwin",
    "macos-arm64": "aarch64-apple-darwin",
    "windows-x86_64": "x86_64-pc-windows-msvc",
    "windows-arm64": "aarch64-pc-windows-msvc",
}
INSTALLER = r'''#!/usr/bin/env bash
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
PREFIX="$DATA_HOME/tuneux-max"
APP_DIR="$DATA_HOME/applications"
mkdir -p "$PREFIX" "$APP_DIR" "$HOME/.local/bin" "$DATA_HOME/icons"
# 只拷程序文件，不整目录复制：bin/ 里若混有用户数据（*.toml / *.log，例如在
# 解包目录里试运行过），整目录复制会把它们盖到用户已安装的配置与播放列表上
#（020「升级与卸载保护」：覆盖安装不得清空或改写生成物）。
for ITEM in tuneux-max locales plugins ffmpeg; do
  if [ -e "$HERE/bin/$ITEM" ]; then cp -R "$HERE/bin/$ITEM" "$PREFIX/"; fi
done
chmod +x "$PREFIX/tuneux-max"
chmod +x "$PREFIX/ffmpeg/bin/ffmpeg" "$PREFIX/ffmpeg/bin/ffprobe"
ln -sfn "$PREFIX/tuneux-max" "$HOME/.local/bin/tuneux-max"
EXEC="$PREFIX/tuneux-max"
ESCAPED="$(printf '%s\n' "$EXEC" | sed 's/[&|]/\\&/g')"
sed "s|^Exec=.*|Exec=\"$ESCAPED\"|" "$HERE/tuneux-max.desktop" > "$APP_DIR/tuneux-max.desktop"
cp -R "$HERE/icons/hicolor/." "$DATA_HOME/icons/hicolor/"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f "$DATA_HOME/icons/hicolor" >/dev/null 2>&1 || true
printf 'Installed tuneux-max at %s\n' "$HOME/.local/bin/tuneux-max"
'''


def require_file(path: Path) -> Path:
    if not path.is_file() or path.stat().st_size == 0:
        raise ValueError(f"required file missing or empty: {path}")
    return path


def copy_file(source: Path, destination: Path):
    require_file(source)
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(source, destination)


def copy_tree(source: Path, destination: Path):
    if not source.is_dir():
        raise ValueError(f"required directory missing: {source}")
    shutil.copytree(source, destination, dirs_exist_ok=True)


def write_text(path: Path, text: str, executable: bool = False):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")
    if executable:
        path.chmod(path.stat().st_mode | 0o111)


def copy_documents(root: Path, repo: Path, product: str, version: str):
    manual = (repo / f"使用手册-{product}.txt").read_text(encoding="utf-8")
    write_text(root / f"使用手册-{product}.txt", manual.replace("__VERSION__", version))
    copy_file(repo / "LICENSE", root / "LICENSE")
    copy_file(repo / "THIRD-PARTY-LICENSES.txt", root / "THIRD-PARTY-LICENSES.txt")


def copy_locales(root: Path, repo: Path):
    copy_tree(repo / "locales", root / "locales")


def copy_plugins(root: Path, repo: Path):
    copy_tree(repo / "plugins", root / "plugins")


def copy_ffmpeg(root: Path, source: Path, windows: bool):
    suffix = ".exe" if windows else ""
    for relative in (
        f"bin/ffmpeg{suffix}", f"bin/ffprobe{suffix}",
        "licenses/COPYING.LGPLv2.1", "VERSIONS.txt",
    ):
        require_file(source / relative)
    copy_tree(source, root)
    for tool in ("ffmpeg", "ffprobe"):
        path = root / "bin" / f"{tool}{suffix}"
        path.chmod(path.stat().st_mode | 0o111)


def max_info_plist(version: str, platform: str) -> str:
    minimum = "11.0" if platform == "macos-arm64" else "10.13"
    return f'''<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleDevelopmentRegion</key><string>zh_CN</string>
<key>CFBundleExecutable</key><string>tuneux-max</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>CFBundleIdentifier</key><string>studio.tuneux.max</string>
<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
<key>CFBundleName</key><string>tuneux-max</string>
<key>CFBundleDisplayName</key><string>tuneux-max</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>{version}</string>
<key>CFBundleVersion</key><string>{version}</string>
<key>LSMinimumSystemVersion</key><string>{minimum}</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
'''


def make_package(staging: Path, product: str, platform: str, version: str, binary: Path,
                 ffmpeg: Path, repo: Path):
    windows = platform.startswith("windows-")
    executable = product + (".exe" if windows else "")
    if product == "tuneux-max" and platform.startswith("macos-"):
        package = staging / f"tuneux-max-{version}-{platform}"
        app = package / "tuneux-max.app" / "Contents"
        copy_file(binary, app / "MacOS" / "tuneux-max")
        (app / "MacOS" / "tuneux-max").chmod(0o755)
        copy_locales(app / "MacOS", repo)
        copy_plugins(app / "MacOS", repo)
        copy_documents(app / "Resources", repo, product, version)
        manual = (repo / f"使用手册-{product}.txt").read_text(encoding="utf-8")
        write_text(package / f"使用手册-{product}.txt", manual.replace("__VERSION__", version))
        copy_file(repo / "LICENSE", package / "LICENSE")
        copy_file(repo / "crates/tuneux-max/assets/LICENSE-SarasaMonoSC-OFL.txt",
                  app / "Resources" / "LICENSE-SarasaMonoSC-OFL.txt")
        copy_file(repo / "assets/AppIcon.icns", app / "Resources" / "AppIcon.icns")
        write_text(app / "Info.plist", max_info_plist(version, platform))
        copy_ffmpeg(app / "Resources" / "ffmpeg", ffmpeg, windows)
        return package, True
    if product == "tuneux-max" and platform.startswith("linux-"):
        package = staging / f"tuneux-max-{version}-{platform}"
        copy_file(binary, package / "bin" / "tuneux-max")
        (package / "bin" / "tuneux-max").chmod(0o755)
        copy_locales(package / "bin", repo)
        copy_plugins(package / "bin", repo)
        copy_ffmpeg(package / "bin" / "ffmpeg", ffmpeg, windows)
        copy_documents(package, repo, product, version)
        copy_file(repo / "crates/tuneux-max/assets/LICENSE-SarasaMonoSC-OFL.txt",
                  package / "LICENSE-SarasaMonoSC-OFL.txt")
        copy_tree(repo / "assets/hicolor", package / "icons" / "hicolor")
        desktop = (repo / "tools/tuneux-max.desktop").read_text(encoding="utf-8")
        desktop = desktop.replace("__EXEC__", "tuneux-max").replace("__ICON__", "tuneux-max")
        if "__" in desktop or "Terminal=false" not in desktop:
            raise ValueError("invalid Linux desktop template")
        write_text(package / "tuneux-max.desktop", desktop)
        write_text(package / "install.sh", INSTALLER, executable=True)
        return package, True

    package = staging / "payload"
    copy_file(binary, package / executable)
    copy_documents(package, repo, product, version)
    copy_locales(package, repo)
    if product == "tuneux-fx":
        copy_file(repo / "插件开发指南.txt", package / "插件开发指南.txt")
    if product in {"tuneux-fx", "tuneux-max"}:
        copy_plugins(package, repo)
    if product == "tuneux-max":
        copy_file(repo / "crates/tuneux-max/assets/LICENSE-SarasaMonoSC-OFL.txt",
                  package / "LICENSE-SarasaMonoSC-OFL.txt")
    copy_ffmpeg(package / "ffmpeg", ffmpeg, windows)
    return package, False


def archive_package(package: Path, archive: Path, keep_parent: bool):
    files = sorted(path for path in package.rglob("*") if path.is_file())
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as output:
            for path in files:
                relative = path.relative_to(package).as_posix()
                name = f"{package.name}/{relative}" if keep_parent else relative
                output.write(path, name)
    else:
        with tarfile.open(archive, "w:gz") as output:
            for path in files:
                relative = path.relative_to(package).as_posix()
                name = f"{package.name}/{relative}" if keep_parent else f"./{relative}"
                output.add(path, arcname=name, recursive=False)


def host_platform_name() -> str:
    machine = host_platform.machine().lower()
    arch = "arm64" if machine in {"arm64", "aarch64"} else "x86_64"
    if sys.platform == "win32":
        return f"windows-{arch}"
    if sys.platform == "darwin":
        return f"macos-{arch}"
    return f"linux-{arch}"


def main():
    repo = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description="build and validate a standard tuneux release archive")
    parser.add_argument("--product", required=True, choices=PRODUCTS)
    parser.add_argument("--platform", choices=PLATFORMS, default=host_platform_name())
    parser.add_argument("--version")
    parser.add_argument("--target", choices=sorted(set(TARGETS.values())))
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--ffmpeg", type=Path)
    parser.add_argument("--out", type=Path, default=repo / "dist")
    parser.add_argument("--no-build", action="store_true")
    parser.add_argument("--allow-missing-ffmpeg", action="store_true")
    args = parser.parse_args()

    if args.allow_missing_ffmpeg and args.platform not in {"linux-arm64", "windows-arm64"}:
        parser.error("--allow-missing-ffmpeg only applies to the two documented fallback platforms")
    if args.version is None:
        with (repo / "crates" / args.product / "Cargo.toml").open("rb") as source:
            args.version = tomllib.load(source)["package"]["version"]
    args.out.mkdir(parents=True, exist_ok=True)
    extension = "zip" if args.platform.startswith("windows-") or args.platform.startswith("macos-") and args.product == "tuneux-max" else "tar.gz"
    archive = args.out / f"{args.product}-{args.version}-{args.platform}.{extension}"
    archive.unlink(missing_ok=True)
    if not args.no_build:
        command = ["cargo", "build", "--release", "--locked", "-p", args.product]
        if args.target:
            command.extend(["--target", args.target])
        subprocess.run(command, cwd=repo, check=True)

    binary = args.binary
    if binary is None:
        target = args.target or TARGETS[args.platform]
        binary = repo / "target" / target / "release" / (
            args.product + (".exe" if args.platform.startswith("windows-") else "")
        )
        if not args.target:
            binary = repo / "target" / "release" / binary.name
    binary = binary.resolve()
    require_file(binary)

    ffmpeg = (args.ffmpeg or repo.parent / "ffmpeg" / "build" / "ffmpeg").resolve()
    ffmpeg_present = ffmpeg.exists()
    if not ffmpeg_present and not args.allow_missing_ffmpeg:
        parser.error(f"complete FFmpeg component required: {ffmpeg}")
    with tempfile.TemporaryDirectory(prefix=".package-release-", dir=args.out) as temporary:
        package, keep_parent = make_package(
            Path(temporary), args.product, args.platform, args.version, binary,
            ffmpeg, repo,
        ) if ffmpeg_present else make_package_without_ffmpeg(
            Path(temporary), args.product, args.platform, args.version, binary, repo,
        )
        archive_package(package, archive, keep_parent)
    try:
        command = [
            sys.executable, str(repo / "tools" / "assert-release-package.py"),
            str(archive), args.product, args.platform,
        ]
        if args.allow_missing_ffmpeg:
            command.append("--allow-missing-ffmpeg")
        subprocess.run(command, cwd=repo, check=True)
    except Exception:
        archive.unlink(missing_ok=True)
        raise
    print(f"OK {archive}")


def make_package_without_ffmpeg(staging: Path, product: str, platform: str, version: str,
                                binary: Path, repo: Path):
    package = staging / "payload"
    copy_file(binary, package / (product + (".exe" if platform.startswith("windows-") else "")))
    copy_documents(package, repo, product, version)
    copy_locales(package, repo)
    if product == "tuneux-fx":
        copy_file(repo / "插件开发指南.txt", package / "插件开发指南.txt")
        copy_plugins(package, repo)
    return package, False


if __name__ == "__main__":
    main()
