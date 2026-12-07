#!/bin/bash
# Write the AUR files (PKGBUILD and .SRCINFO) for the released version to
# dist/aur. The v<version> tag must already be on GitHub.
set -euo pipefail

project_root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
pkgbuild="$project_root/packaging/arch/PKGBUILD"
version=$(sed -n 's/^pkgver=//p' "$pkgbuild")
output_dir="$project_root/dist/aur"
url="https://github.com/budsft/krotrek/archive/refs/tags/v$version.tar.gz"

work_dir=$(mktemp -d)
trap 'rm -rf "$work_dir"' EXIT
archive="$work_dir/krotrek-$version.tar.gz"

if ! curl -fsSL -o "$archive" "$url"; then
  echo "error: cannot download $url; has v$version been released?" >&2
  exit 1
fi

# Catch a tag whose Cargo.toml version differs from the PKGBUILD.
archive_version=$(tar -xzOf "$archive" "krotrek-$version/Cargo.toml" |
  sed -n 's/^version = "\(.*\)"$/\1/p')
if [ "$archive_version" != "$version" ]; then
  echo "error: archive has version $archive_version, PKGBUILD has $version" >&2
  exit 1
fi

checksum=$(b2sum "$archive" | cut -d' ' -f1)
mkdir -p "$output_dir"
sed -e '/^# The tag does not exist until/d' \
  -e "s/^b2sums=('SKIP')$/b2sums=('$checksum')/" \
  "$pkgbuild" > "$output_dir/PKGBUILD"
grep -q "^b2sums=('$checksum')$" "$output_dir/PKGBUILD"

cd "$output_dir"
makepkg --printsrcinfo > .SRCINFO
echo "Wrote $output_dir/PKGBUILD and .SRCINFO for krotrek $version"
