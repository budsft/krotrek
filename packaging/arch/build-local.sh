#!/bin/bash
set -euo pipefail

project_root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$project_root/Cargo.toml" | head -n 1)
pkgbuild_version=$(sed -n 's/^pkgver=//p' "$project_root/packaging/arch/PKGBUILD")
if [ "$version" != "$pkgbuild_version" ]; then
  echo "error: Cargo.toml version $version does not match PKGBUILD pkgver $pkgbuild_version" >&2
  exit 1
fi
build_root="$project_root/target/arch-package"
archive="$build_root/krotrek-$version.tar.gz"
output_dir="$project_root/dist"

if ! command -v makepkg >/dev/null 2>&1; then
  echo 'error: makepkg is required; run this helper on Arch Linux' >&2
  exit 1
fi

rm -rf "$build_root"
mkdir -p "$build_root" "$output_dir"
cp "$project_root/packaging/arch/PKGBUILD" "$build_root/PKGBUILD"

tar \
  --exclude='./.git' \
  --exclude='./dist' \
  --exclude='./target' \
  --exclude='*.deb' \
  --transform="s,^\.,krotrek-$version," \
  -C "$project_root" \
  -czf "$archive" \
  .

source_b2sum=$(b2sum "$archive" | cut -d' ' -f1)

cd "$build_root"
export KROTREK_SOURCE_ARCHIVE="file://$archive"
export KROTREK_SOURCE_B2SUM="$source_b2sum"
export PKGDEST="$output_dir"
makepkg --clean --cleanbuild --force "$@"
