#!/usr/bin/env python3
import argparse
import hashlib
import re
import tarfile
import zipfile
from pathlib import Path, PurePosixPath


class Package:
    def __init__(self, path: Path):
        self.path = path
        self.members: dict[str, object] = {}
        if path.name.endswith(".zip"):
            self.archive = zipfile.ZipFile(path)
            self.kind = "zip"
            for info in self.archive.infolist():
                if info.is_dir():
                    continue
                name = self._checked_name(info.filename)
                if name in self.members:
                    raise ValueError(f"重复归档路径：{name}")
                self.members[name] = info
        elif path.name.endswith(".tar.gz") or path.name.endswith(".tgz"):
            self.archive = tarfile.open(path, "r:gz")
            self.kind = "tar"
            for info in self.archive.getmembers():
                if info.isdir():
                    continue
                if not info.isfile():
                    raise ValueError(f"归档含非常规文件：{info.name}")
                name = self._checked_name(info.name)
                if name in self.members:
                    raise ValueError(f"重复归档路径：{name}")
                self.members[name] = info
        else:
            raise ValueError(f"不支持的发布包格式：{path.name}")

    @staticmethod
    def _checked_name(name: str) -> str:
        normalized = name.replace("\\", "/")
        while normalized.startswith("./"):
            normalized = normalized[2:]
        path = PurePosixPath(normalized)
        if path.is_absolute() or ".." in path.parts:
            raise ValueError(f"不安全归档路径：{name}")
        return normalized

    def close(self):
        self.archive.close()

    def find(self, suffix: str) -> list[str]:
        suffix = suffix.strip("/")
        return sorted(
            name for name in self.members
            if name == suffix or name.endswith("/" + suffix)
        )

    def require(self, suffix: str, allow_multiple: bool = False) -> str:
        matches = self.find(suffix)
        if not matches:
            raise ValueError(f"缺少文件：{suffix}")
        if len(matches) > 1 and not allow_multiple:
            raise ValueError(f"文件路径不唯一：{suffix} -> {matches}")
        for name in matches:
            info = self.members[name]
            size = info.file_size if self.kind == "zip" else info.size
            if size == 0:
                raise ValueError(f"必需文件为空：{name}")
        return matches[0]

    def read(self, name: str) -> bytes:
        if self.kind == "zip":
            return self.archive.read(self.members[name])
        extracted = self.archive.extractfile(self.members[name])
        if extracted is None:
            raise ValueError(f"无法读取归档文件：{name}")
        return extracted.read()

    def digest(self, name: str) -> str:
        digest = hashlib.sha256()
        if self.kind == "zip":
            stream = self.archive.open(self.members[name])
        else:
            stream = self.archive.extractfile(self.members[name])
        if stream is None:
            raise ValueError(f"无法读取归档文件：{name}")
        with stream:
            for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(chunk)
        return digest.hexdigest()


def require_text(package: Package, suffix: str, allow_multiple: bool = False):
    for name in package.find(suffix):
        text = package.read(name).decode("utf-8")
        if "__VERSION__" in text:
            raise ValueError(f"版本占位符未替换：{name}")
    package.require(suffix, allow_multiple=allow_multiple)


def check_plugins(package: Package, source_root: Path):
    expected = {
        path.relative_to(source_root / "plugins").as_posix()
        for path in (source_root / "plugins").iterdir()
        if path.is_file()
    }
    if not expected:
        raise ValueError("仓库 plugins/ 为空")
    actual = set()
    for name in package.members:
        match = re.search(r"(?:^|/)plugins/(.+)$", name)
        if match:
            actual.add(match.group(1))
    if actual != expected:
        missing = sorted(expected - actual)
        extra = sorted(actual - expected)
        raise ValueError(f"插件清单不一致；缺少={missing}；多出={extra}")
    for relative in sorted(expected):
        package.require(f"plugins/{relative}")


def check_ffmpeg(package: Package, prefix: str, windows: bool):
    executable = ".exe" if windows else ""
    versions_name = package.require(f"{prefix}/VERSIONS.txt")
    versions = package.read(versions_name).decode("utf-8")
    for tool in ("ffmpeg", "ffprobe"):
        name = package.require(f"{prefix}/bin/{tool}{executable}")
        match = re.search(rf"^\s*{tool}\s*=\s*([0-9a-fA-F]{{64}})\s*$", versions, re.MULTILINE)
        if not match:
            raise ValueError(f"VERSIONS.txt 缺少 {tool} SHA-256")
        actual = package.digest(name)
        if actual.lower() != match.group(1).lower():
            raise ValueError(f"{tool} 哈希与 VERSIONS.txt 不一致")
    package.require(f"{prefix}/licenses/COPYING.LGPLv2.1")


def check_package(package: Package, product: str, platform: str, source_root: Path,
                  allow_missing_ffmpeg: bool = False):
    windows = platform.startswith("windows-")
    manual = f"使用手册-{product}.txt"
    require_text(package, manual, allow_multiple=platform.startswith("macos-") and product == "tuneux-max")
    package.require("THIRD-PARTY-LICENSES.txt")
    package.require("LICENSE", allow_multiple=platform.startswith("macos-") and product == "tuneux-max")

    if product == "tuneux-max":
        executable = "tuneux-max.exe" if windows else "tuneux-max"
        if platform.startswith("macos-"):
            package.require(f"tuneux-max.app/Contents/MacOS/{executable}")
            package.require("tuneux-max.app/Contents/MacOS/locales/en.txt")
            package.require("tuneux-max.app/Contents/Resources/AppIcon.icns")
            require_text(package, "tuneux-max.app/Contents/Info.plist")
            ffmpeg_prefix = "tuneux-max.app/Contents/Resources/ffmpeg"
        elif platform.startswith("linux-"):
            package.require(f"bin/{executable}")
            package.require("bin/locales/en.txt")
            package.require("install.sh")
            require_text(package, "tuneux-max.desktop")
            if not package.find("apps/tuneux-max.png"):
                raise ValueError("缺少 hicolor 应用图标")
            ffmpeg_prefix = "bin/ffmpeg"
        else:
            package.require(executable)
            package.require("locales/en.txt")
            ffmpeg_prefix = "ffmpeg"
        package.require("LICENSE-SarasaMonoSC-OFL.txt")
        check_plugins(package, source_root)
        check_ffmpeg(package, ffmpeg_prefix, windows)
        return

    executable = f"{product}.exe" if windows else product
    package.require(executable)
    package.require("locales/en.txt")
    if product == "tuneux-fx":
        package.require("插件开发指南.txt")
        check_plugins(package, source_root)
    fallback = allow_missing_ffmpeg and platform in {"linux-arm64", "windows-arm64"}
    if not fallback:
        check_ffmpeg(package, "ffmpeg", windows)


def main():
    parser = argparse.ArgumentParser(description="校验 tuneux 发布压缩包的必需文件与 FFmpeg 哈希")
    parser.add_argument("archive", type=Path)
    parser.add_argument("product", choices=["tuneux", "tuneux-fx", "tuneux-max"])
    parser.add_argument("platform", choices=[
        "linux-x86_64", "linux-arm64", "macos-x86_64", "macos-arm64",
        "windows-x86_64", "windows-arm64",
    ])
    parser.add_argument("--source-root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--allow-missing-ffmpeg", action="store_true")
    args = parser.parse_args()
    package = Package(args.archive)
    try:
        check_package(package, args.product, args.platform, args.source_root.resolve(),
                      args.allow_missing_ffmpeg)
    finally:
        package.close()
    print(f"OK {args.archive.name}: {len(package.members)} files; contents and hashes verified")


if __name__ == "__main__":
    main()
