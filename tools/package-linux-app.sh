#!/usr/bin/env bash
# 兼容入口：参数与原 package-linux-app.sh 相同，实际统一由 package-release.py 执行。
set -euo pipefail

if [ "$#" -lt 3 ] || [ "$#" -gt 4 ]; then
  echo "用法：bash tools/package-linux-app.sh <二进制> <版本> <输出目录> [ffmpeg目录]" >&2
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

"$PYTHON" "$REPO_ROOT/tools/package-release.py" \
  --product tuneux-max \
  --platform linux-x86_64 \
  --version "$2" \
  --no-build \
  --binary "$1" \
  --ffmpeg "${4:-$REPO_ROOT/../ffmpeg/build/ffmpeg}" \
  --out "$3"
