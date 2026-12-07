#!/usr/bin/env bash
# Builds the release files into dist/: the Fedora package (tabjam-<version>.x86_64.rpm) and the Windows program
# (TabJam-<version>.exe), both inside a podman container, so neither the MinGW toolchain nor rpm tools have to be
# installed here. The Linux binary is built on the container's older glibc, so it runs on any recent Fedora.
#
# The .exe carries SDL3.dll inside it (see src/audio/sdl.rs); the official SDL3 build for Windows is downloaded
# from libsdl-org's GitHub releases once and kept in dist/. The build's target/ is cleaned afterwards.
#
# Publish with: gh release create v<version> dist/tabjam-<version>*.rpm dist/TabJam-<version>.exe
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
sdl=3.4.22
image=tabjam-xbuild
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$repo/Cargo.toml" | head -1)
dist=$repo/dist
mkdir -p "$dist"

if [ ! -f "$dist/SDL3-$sdl.dll" ]; then
    tmp=$(mktemp -d)
    curl -fsSL -o "$tmp/sdl.zip" "https://github.com/libsdl-org/SDL/releases/download/release-$sdl/SDL3-$sdl-win32-x64.zip"
    unzip -q -o "$tmp/sdl.zip" SDL3.dll -d "$tmp"
    mv "$tmp/SDL3.dll" "$dist/SDL3-$sdl.dll"
    rm -rf "$tmp"
fi

podman build -q -t "$image" -f - "$repo/tools" <<'CONTAINERFILE' >/dev/null
FROM docker.io/library/rust:latest
RUN apt-get update && apt-get install -y --no-install-recommends gcc-mingw-w64-x86-64 && rm -rf /var/lib/apt/lists/*
RUN rustup target add x86_64-pc-windows-gnu && cargo install cargo-generate-rpm
CONTAINERFILE

podman run --rm -v "$repo:/src:Z" -w /src -e TABJAM_SDL3_DLL="/src/dist/SDL3-$sdl.dll" "$image" sh -ec "
    cargo build --release --quiet
    cargo generate-rpm --output dist/
    cargo build --release --quiet --target x86_64-pc-windows-gnu
    cp target/x86_64-pc-windows-gnu/release/tabjam.exe dist/TabJam-$version.exe
    cargo clean --quiet
"

ls -l "$dist"/tabjam-"$version"*.rpm "$dist/TabJam-$version.exe"
