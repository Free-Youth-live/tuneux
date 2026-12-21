#!/usr/bin/env bash

HOST_KIND="$(uname -s)"
case "$HOST_KIND" in
    MINGW*|MSYS*|CYGWIN*)
        HOST_KIND=windows
        HOST_PREBUILT=windows-x86_64
        EXE_SUFFIX=.exe
        HOST_FFI_LIBRARY=tuneux_ffilayerx.dll
        ;;
    Linux)
        HOST_KIND=linux
        HOST_PREBUILT=linux-x86_64
        EXE_SUFFIX=
        HOST_FFI_LIBRARY=libtuneux_ffilayerx.so
        ;;
    Darwin)
        HOST_KIND=macos
        HOST_PREBUILT=darwin-x86_64
        EXE_SUFFIX=
        HOST_FFI_LIBRARY=libtuneux_ffilayerx.dylib
        ;;
    *)
        echo "不支持的宿主系统：$HOST_KIND" >&2
        return 1
        ;;
esac

sha256_file() {
    if [ "$HOST_KIND" = macos ]; then
        shasum -a 256 "$1"
    else
        sha256sum "$1"
    fi
}

sha256_files() {
    for file in "$@"; do
        sha256_file "$file"
    done
}

host_cpu_count() {
    if command -v nproc >/dev/null 2>&1; then
        nproc
    elif command -v sysctl >/dev/null 2>&1; then
        sysctl -n hw.ncpu
    else
        echo 4
    fi
}
