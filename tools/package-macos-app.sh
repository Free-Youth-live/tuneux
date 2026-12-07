#!/usr/bin/env bash
# 兼容入口：参数与原 package-macos-app.sh 相同，实际统一由 package-release.py 执行。
set -euo pipefail

if [ "$#" -lt 3 ] || [ "$#" -gt 4 ]; then
  echo "用法：bash tools/package-macos-app.sh <二进制> <版本> <输出目录> [ffmpeg目录]" >&2
  exit 2
fi

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
PYTHON="${PYTHON:-python3}"
if ! command -v "$PYTHON" >/dev/null 2>&1; then
  PYTHON=python
fi
if ! command -v "$PYTHON" >/dev/null 2>&1; then
  echo "需要 Python 3.11+；可用 PYTHON 指定解释器" >&2
  exit 1
fi

ARCH="${TUNEUX_MAC_ARCH:-}"
if [ -z "$ARCH" ]; then
  case "$(uname -m)" in
    x86_64|amd64) ARCH=macos-x86_64 ;;
    arm64|aarch64) ARCH=macos-arm64 ;;
    *) echo "无法识别 macOS 架构；请设置 TUNEUX_MAC_ARCH" >&2; exit 1 ;;
  esac
fi

"$PYTHON" "$REPO_ROOT/tools/package-release.py" \
  --product tuneux-max \
  --platform "$ARCH" \
  --version "$2" \
  --no-build \
  --binary "$1" \
  --ffmpeg "${4:-$REPO_ROOT/../ffmpeg/build/ffmpeg}" \
  --out "$3"
