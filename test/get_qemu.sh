#!/usr/bin/env bash
# Fetch a portable QEMU for Windows (+ OVMF in share/edk2-x86_64-code.fd) into test/qemu/ without admin.
# The NSIS installer is unpacked with a portable 7-Zip; nothing from the download is executed except 7-Zip.
set -euo pipefail
cd "$(dirname "$0")"
VER=20260811
SHA=5bcf9eed634e8575a37b74f445af41a2fe4106da512d0c30c368301d4c105037fdfab40a5287367a28a957624cddebbc8c07e16c88ab6634f554cdf3d16bf543
mkdir -p qemu/dl
cd qemu
[ -f dl/7zr.exe ] || curl -sSL -o dl/7zr.exe https://www.7-zip.org/a/7zr.exe
[ -f dl/7z2301-x64.exe ] || curl -sSL -o dl/7z2301-x64.exe https://www.7-zip.org/a/7z2301-x64.exe
[ -f 7zip/7z.exe ] || dl/7zr.exe x -y -o7zip dl/7z2301-x64.exe >/dev/null
[ -f dl/qemu-w64-setup-$VER.exe ] || curl -sSL -o dl/qemu-w64-setup-$VER.exe https://qemu.weilnetz.de/w64/qemu-w64-setup-$VER.exe
echo "$SHA *dl/qemu-w64-setup-$VER.exe" | sha512sum -c -
[ -f qemu/qemu-system-x86_64.exe ] || 7zip/7z.exe x -y -oqemu dl/qemu-w64-setup-$VER.exe >/dev/null
qemu/qemu-system-x86_64.exe --version | head -1
ls qemu/share/edk2-x86_64-code.fd qemu/share/edk2-i386-vars.fd
