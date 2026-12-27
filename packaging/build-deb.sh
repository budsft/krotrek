#!/bin/sh
set -eu

project_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$project_root/Cargo.toml" | head -n 1)
architecture=$(dpkg --print-architecture)
package_root="$project_root/target/debian-package/krotrek_${version}_${architecture}"
output_dir="$project_root/dist"

cd "$project_root"
cargo build --release --locked --workspace

rm -rf "$package_root"
install -Dm755 target/release/krotrekd "$package_root/usr/lib/krotrek/krotrekd"
install -Dm755 target/release/krotrek "$package_root/usr/bin/krotrek"
install -Dm644 packaging/systemd/krotrekd.service "$package_root/usr/lib/systemd/user/krotrekd.service"
install -Dm644 packaging/io.github.budsft.krotrek.desktop "$package_root/usr/share/applications/io.github.budsft.krotrek.desktop"
install -Dm644 packaging/io.github.budsft.krotrek.metainfo.xml "$package_root/usr/share/metainfo/io.github.budsft.krotrek.metainfo.xml"
install -Dm644 packaging/krotrek.svg "$package_root/usr/share/icons/hicolor/scalable/apps/io.github.budsft.krotrek.svg"
install -Dm644 packaging/krotrek-achievement.svg "$package_root/usr/share/icons/hicolor/scalable/apps/io.github.budsft.krotrek-achievement.svg"
strip --strip-unneeded "$package_root/usr/bin/krotrek" "$package_root/usr/lib/krotrek/krotrekd"

installed_size=$(du -sk "$package_root/usr" | cut -f1)
mkdir -p "$package_root/DEBIAN" "$output_dir"
cat >"$package_root/DEBIAN/control" <<EOF
Package: krotrek
Version: $version
Architecture: $architecture
Maintainer: budsft <budsft@gmail.com>
Section: utils
Priority: optional
Installed-Size: $installed_size
Depends: libc6, libgcc-s1, libstdc++6, libqt6core6t64, libqt6gui6, libqt6widgets6, libqt6qml6, libqt6quick6, libqt6quickcontrols2-6, qml6-module-org-kde-kirigami, qml6-module-qtquick-controls, qml6-module-qtquick-dialogs, qml6-module-qtquick-layouts, systemd
Description: lightweight offline game playtime and achievement tracker
 Krotrek records playtime and offline achievement unlocks locally. It can
 optionally sync them to a self-hosted Krollect server. Its Qt/Kirigami
 window runs on demand while an unprivileged Rust user daemon performs
 lightweight background tracking.
EOF

dpkg-deb --root-owner-group --build "$package_root" "$output_dir/krotrek_${version}_${architecture}.deb"
