#!/bin/sh
# Usage: sh scripts/package-appimage.sh unpacked-player-dir output.AppImage [runtime]
# The AppDir includes the same notices and desktop entry as the Linux archive.
set -eu
src=${1:?missing input directory}
out=${2:?missing output file}
test ! -e "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
runtime=${3:-"$work/runtime"}
if [ -z "${3:-}" ]; then
    curl -fsSL https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 -o "$runtime"
fi
echo "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d  $runtime" | sha256sum -c -
mkdir "$work/AppDir"
for file in rust-player rust-player.png rust-player.desktop LICENSE README.md THIRD-PARTY-NOTICES.md; do
    cp "$src/$file" "$work/AppDir/"
done
chmod 755 "$work/AppDir/rust-player"
ln -s rust-player "$work/AppDir/AppRun"
ln -s rust-player.png "$work/AppDir/.DirIcon"
mksquashfs "$work/AppDir" "$work/payload" -root-owned -comp gzip -noappend -no-progress
cat "$runtime" "$work/payload" > "$out"
chmod 755 "$out"
(cd "$(dirname "$out")" && sha256sum "$(basename "$out")" > "$(basename "$out").sha256")
