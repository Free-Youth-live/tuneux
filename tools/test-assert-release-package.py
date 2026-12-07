#!/usr/bin/env python3
import hashlib
import os
import re
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
VALIDATOR = REPO / "tools" / "assert-release-package.py"
PLUGINS = REPO / "plugins"


def write(root: Path, relative: str, content: bytes = b"content"):
    path = root / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content)
    return path


def add_ffmpeg(root: Path, prefix: str, windows: bool = False):
    executable = ".exe" if windows else ""
    versions = []
    for tool in ("ffmpeg", "ffprobe"):
        content = f"test {tool} binary".encode()
        write(root, f"{prefix}/bin/{tool}{executable}", content)
        versions.append(f"  {tool}  = {hashlib.sha256(content).hexdigest()}")
    write(root, f"{prefix}/licenses/COPYING.LGPLv2.1")
    write(root, f"{prefix}/VERSIONS.txt", "\n".join(versions).encode())


def add_plugins(root: Path, prefix: str = "plugins"):
    for source in PLUGINS.iterdir():
        if source.is_file():
            write(root, f"{prefix}/{source.name}", source.read_bytes())


def add_common(root: Path, product: str):
    write(root, f"使用手册-{product}.txt", "tuneux 0.0-test".encode())
    write(root, "THIRD-PARTY-LICENSES.txt")
    write(root, "LICENSE")


def make_tui(root: Path, product: str, platform: str):
    windows = platform.startswith("windows-")
    executable = product + (".exe" if windows else "")
    write(root, executable)
    write(root, "locales/en.txt")
    add_common(root, product)
    if product == "tuneux-fx":
        write(root, "插件开发指南.txt")
        add_plugins(root)
    add_ffmpeg(root, "ffmpeg", windows)


def make_max(root: Path, platform: str):
    windows = platform.startswith("windows-")
    if platform.startswith("macos-"):
        app = "tuneux-max.app/Contents"
        write(root, f"{app}/MacOS/tuneux-max")
        write(root, f"{app}/MacOS/locales/en.txt")
        write(root, f"{app}/Resources/AppIcon.icns")
        write(root, f"{app}/Info.plist", b"<plist>0.0-test</plist>")
        write(root, f"{app}/Resources/使用手册-tuneux-max.txt", b"0.0-test")
        write(root, f"{app}/Resources/THIRD-PARTY-LICENSES.txt")
        write(root, f"{app}/Resources/LICENSE")
        write(root, f"{app}/Resources/LICENSE-SarasaMonoSC-OFL.txt")
        add_plugins(root, f"{app}/MacOS/plugins")
        add_ffmpeg(root, f"{app}/Resources/ffmpeg")
        write(root, "使用手册-tuneux-max.txt", b"0.0-test")
        write(root, "LICENSE")
    elif platform.startswith("linux-"):
        write(root, "bin/tuneux-max")
        write(root, "bin/locales/en.txt")
        write(root, "install.sh")
        write(root, "tuneux-max.desktop", b"Terminal=false")
        write(root, "icons/hicolor/256x256/apps/tuneux-max.png")
        add_common(root, "tuneux-max")
        write(root, "LICENSE-SarasaMonoSC-OFL.txt")
        add_plugins(root, "bin/plugins")
        add_ffmpeg(root, "bin/ffmpeg")
    else:
        write(root, "tuneux-max.exe")
        write(root, "locales/en.txt")
        add_common(root, "tuneux-max")
        write(root, "LICENSE-SarasaMonoSC-OFL.txt")
        add_plugins(root)
        add_ffmpeg(root, "ffmpeg", windows=True)


def archive(root: Path, path: Path, leading_dot: bool = False):
    files = sorted(item for item in root.rglob("*") if item.is_file())
    if path.name.endswith(".zip"):
        with zipfile.ZipFile(path, "w") as output:
            for item in files:
                output.write(item, f"{root.name}/{item.relative_to(root).as_posix()}")
    else:
        with tarfile.open(path, "w:gz") as output:
            for item in files:
                relative = item.relative_to(root).as_posix()
                name = f"./{relative}" if leading_dot else f"{root.name}/{relative}"
                output.add(item, arcname=name)


class ValidatorTests(unittest.TestCase):
    def setUp(self):
        target = REPO / "target" / "release-validator-tests"
        target.mkdir(parents=True, exist_ok=True)
        self.temp = tempfile.TemporaryDirectory(dir=target)
        self.root = Path(self.temp.name)

    def tearDown(self):
        self.temp.cleanup()

    def run_validator(self, archive_path: Path, product: str, platform: str):
        return subprocess.run(
            [
                sys.executable,
                str(VALIDATOR),
                str(archive_path),
                product,
                platform,
                "--source-root",
                str(REPO),
            ],
            capture_output=True,
            text=True,
            check=False,
        )

    def assert_valid(self, archive_path: Path, product: str, platform: str):
        result = self.run_validator(archive_path, product, platform)
        self.assertEqual(result.returncode, 0, result.stderr)

    def assert_invalid(self, archive_path: Path, product: str, platform: str, message: str):
        result = self.run_validator(archive_path, product, platform)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        stderr = re.sub(
            r"\\u([0-9a-fA-F]{4})",
            lambda match: chr(int(match.group(1), 16)),
            result.stderr,
        )
        self.assertIn(message, stderr)

    def test_tui_tar_with_ffmpeg(self):
        root = self.root / "package"
        make_tui(root, "tuneux", "linux-x86_64")
        output = self.root / "tuneux.tar.gz"
        archive(root, output, leading_dot=True)
        self.assert_valid(output, "tuneux", "linux-x86_64")

    def test_tui_zip_with_all_plugins(self):
        root = self.root / "package"
        make_tui(root, "tuneux-fx", "windows-x86_64")
        output = self.root / "tuneux-fx.zip"
        archive(root, output)
        self.assert_valid(output, "tuneux-fx", "windows-x86_64")

    def test_tui_arm64_with_ffmpeg(self):
        root = self.root / "package"
        make_tui(root, "tuneux", "linux-arm64")
        output = self.root / "tuneux-arm64.tar.gz"
        archive(root, output)
        self.assert_valid(output, "tuneux", "linux-arm64")

    def test_tui_arm64_requires_ffmpeg(self):
        root = self.root / "package"
        make_tui(root, "tuneux", "linux-arm64")
        (root / "ffmpeg/bin/ffmpeg").unlink()
        output = self.root / "tuneux-arm64.tar.gz"
        archive(root, output)
        self.assert_invalid(output, "tuneux", "linux-arm64", "缺少文件：ffmpeg/bin/ffmpeg")

    def test_max_linux_application(self):
        root = self.root / "package"
        make_max(root, "linux-x86_64")
        output = self.root / "max-linux.tar.gz"
        archive(root, output)
        self.assert_valid(output, "tuneux-max", "linux-x86_64")

    def test_max_linux_arm64_application(self):
        root = self.root / "package"
        make_max(root, "linux-arm64")
        output = self.root / "max-linux-arm64.tar.gz"
        archive(root, output)
        self.assert_valid(output, "tuneux-max", "linux-arm64")

    def test_max_windows_application(self):
        root = self.root / "package"
        make_max(root, "windows-x86_64")
        output = self.root / "max-windows.zip"
        archive(root, output)
        self.assert_valid(output, "tuneux-max", "windows-x86_64")

    def test_max_windows_arm64_application(self):
        root = self.root / "package"
        make_max(root, "windows-arm64")
        output = self.root / "max-windows-arm64.zip"
        archive(root, output)
        self.assert_valid(output, "tuneux-max", "windows-arm64")

    def test_max_macos_application(self):
        root = self.root / "package"
        make_max(root, "macos-arm64")
        output = self.root / "max-macos.zip"
        archive(root, output)
        self.assert_valid(output, "tuneux-max", "macos-arm64")

    def test_missing_executable_fails(self):
        root = self.root / "package"
        make_tui(root, "tuneux", "linux-x86_64")
        (root / "tuneux").unlink()
        output = self.root / "missing.tar.gz"
        archive(root, output)
        self.assert_invalid(output, "tuneux", "linux-x86_64", "缺少文件：tuneux")

    def test_empty_required_file_fails(self):
        root = self.root / "package"
        make_tui(root, "tuneux", "linux-x86_64")
        write(root, "LICENSE", b"")
        output = self.root / "empty.tar.gz"
        archive(root, output)
        self.assert_invalid(output, "tuneux", "linux-x86_64", "必需文件为空")

    def test_wrong_ffmpeg_hash_fails(self):
        root = self.root / "package"
        make_tui(root, "tuneux-fx", "windows-x86_64")
        write(root, "ffmpeg/bin/ffmpeg.exe", b"tampered")
        output = self.root / "hash.zip"
        archive(root, output)
        self.assert_invalid(output, "tuneux-fx", "windows-x86_64", "哈希与 VERSIONS.txt 不一致")

    def test_missing_plugin_signature_fails(self):
        root = self.root / "package"
        make_tui(root, "tuneux-fx", "windows-x86_64")
        (root / "plugins" / "equalizer.sig").unlink()
        output = self.root / "plugin.zip"
        archive(root, output)
        self.assert_invalid(output, "tuneux-fx", "windows-x86_64", "插件清单不一致")

    def test_version_placeholder_fails(self):
        root = self.root / "package"
        make_tui(root, "tuneux", "linux-x86_64")
        write(root, "使用手册-tuneux.txt", b"__VERSION__")
        output = self.root / "version.tar.gz"
        archive(root, output)
        self.assert_invalid(output, "tuneux", "linux-x86_64", "版本占位符未替换")

    def test_unsafe_archive_path_fails(self):
        root = self.root / "package"
        make_tui(root, "tuneux", "linux-x86_64")
        original = self.root / "safe.tar.gz"
        archive(root, original)
        output = self.root / "unsafe.tar.gz"
        with tarfile.open(original, "r:gz") as source, tarfile.open(output, "w:gz") as target:
            for info in source.getmembers():
                target.addfile(info, source.extractfile(info))
            import io
            info = tarfile.TarInfo("../unsafe")
            payload = b"unsafe"
            info.size = len(payload)
            target.addfile(info, io.BytesIO(payload))
        self.assert_invalid(output, "tuneux", "linux-x86_64", "不安全归档路径")

    def run_packager(self, product: str, platform: str, with_ffmpeg: bool = True,
                     allow_missing_ffmpeg: bool = False):
        suffix = ".exe" if platform.startswith("windows-") else ""
        binary = write(self.root / "input", product + suffix)
        ffmpeg = self.root / "ffmpeg-component"
        if with_ffmpeg:
            add_ffmpeg(ffmpeg, ".", platform.startswith("windows-"))
        output = self.root / "out"
        command = [
            sys.executable,
            str(REPO / "tools" / "package-release.py"),
            "--product", product,
            "--platform", platform,
            "--version", "0.0-test",
            "--no-build",
            "--binary", str(binary),
            "--ffmpeg", str(ffmpeg),
            "--out", str(output),
        ]
        if allow_missing_ffmpeg:
            command.append("--allow-missing-ffmpeg")
        result = subprocess.run(
            command,
            capture_output=True,
            text=True,
            check=False,
        )
        extension = "zip" if platform.startswith("windows-") or product == "tuneux-max" and platform.startswith("macos-") else "tar.gz"
        archive_path = output / f"{product}-0.0-test-{platform}.{extension}"
        return result, archive_path, binary

    def test_all_18_standard_packages(self):
        platforms = (
            "linux-x86_64", "linux-arm64", "macos-x86_64", "macos-arm64",
            "windows-x86_64", "windows-arm64",
        )
        for product in ("tuneux", "tuneux-fx", "tuneux-max"):
            for platform in platforms:
                with self.subTest(product=product, platform=platform):
                    result, output, _ = self.run_packager(product, platform)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assert_valid(output, product, platform)

    def test_packager_builds_fx_windows_archive(self):
        result, output, binary = self.run_packager("tuneux-fx", "windows-x86_64")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_valid(output, "tuneux-fx", "windows-x86_64")
        self.assertTrue(binary.exists(), "打包不得删除本地构建产物")

    def test_packager_builds_max_linux_archive(self):
        result, output, binary = self.run_packager("tuneux-max", "linux-x86_64")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_valid(output, "tuneux-max", "linux-x86_64")
        self.assertTrue(binary.exists())

    def test_packager_builds_max_macos_archive(self):
        result, output, binary = self.run_packager("tuneux-max", "macos-arm64")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_valid(output, "tuneux-max", "macos-arm64")
        self.assertTrue(binary.exists())

    def test_packager_rejects_missing_ffmpeg_without_archive(self):
        result, output, _ = self.run_packager("tuneux", "windows-x86_64", with_ffmpeg=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("complete FFmpeg component required", result.stderr)
        self.assertFalse(output.exists())

    def test_packager_allows_explicit_arm64_fallback(self):
        result, output, _ = self.run_packager(
            "tuneux", "linux-arm64", with_ffmpeg=False, allow_missing_ffmpeg=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(output.exists())

    def test_packager_removes_stale_archive_on_failure(self):
        output = self.root / "out"
        stale = output / "tuneux-0.0-test-windows-x86_64.zip"
        write(stale.parent, stale.name, b"stale package")
        result, output, _ = self.run_packager("tuneux", "windows-x86_64", with_ffmpeg=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(output.exists())

    def run_legacy_wrapper(self, script: str, platform: str):
        binary = write(self.root / "input", "tuneux-max")
        ffmpeg = self.root / "ffmpeg-component"
        add_ffmpeg(ffmpeg, ".", platform.startswith("windows-"))
        output = self.root / "out"
        result = subprocess.run(
            ["bash", f"tools/{script}", str(binary), "0.0-test", str(output), str(ffmpeg)],
            cwd=REPO,
            env={**os.environ, "PYTHON": sys.executable, "TUNEUX_MAC_ARCH": platform},
            capture_output=True,
            text=True,
            check=False,
        )
        extension = "zip" if platform.startswith("macos-") else "tar.gz"
        return result, output / f"tuneux-max-0.0-test-{platform}.{extension}", binary

    @unittest.skipIf(os.name == "nt", "Linux shell wrapper requires a POSIX host")
    def test_linux_wrapper_uses_unified_packager(self):
        result, output, binary = self.run_legacy_wrapper("package-linux-app.sh", "linux-x86_64")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_valid(output, "tuneux-max", "linux-x86_64")
        self.assertTrue(binary.exists())

    @unittest.skipIf(os.name == "nt", "macOS shell wrapper requires a POSIX host")
    def test_macos_wrapper_uses_unified_packager(self):
        result, output, binary = self.run_legacy_wrapper("package-macos-app.sh", "macos-x86_64")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assert_valid(output, "tuneux-max", "macos-x86_64")
        self.assertTrue(binary.exists())


if __name__ == "__main__":
    unittest.main()
