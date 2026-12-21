#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --release --locked
version=1.6.0
out="$PWD/downloads/v$version"
mkdir -p "$out"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
pkg="$tmp/pkg"
install -Dm755 target/release/brisa "$pkg/usr/bin/brisa"
install -Dm644 assets/brisa.png "$pkg/usr/share/icons/hicolor/256x256/apps/brisa.png"
install -Dm644 packaging/brisa.desktop "$pkg/usr/share/applications/brisa.desktop"
for f in Guia-Brisa.txt TERCEROS.txt fonts/LICENSE.txt; do
    install -Dm644 "$f" "$pkg/usr/share/doc/brisa/$(basename "$f")"
done
cp -R "$pkg/usr" "$tmp/brisa"
cp packaging/instalar-linux.sh "$tmp/brisa/"
tar -cJf "$out/brisa-$version-linux-x86_64.tar.xz" -C "$tmp" brisa
mkdir "$pkg/DEBIAN"
chmod 755 "$pkg" "$pkg/DEBIAN"
cat > "$pkg/DEBIAN/control" <<CONTROL
Package: brisa
Version: $version
Section: mail
Priority: optional
Architecture: amd64
Maintainer: Brisa <328409389+huguitozz@users.noreply.github.com>
Homepage: https://github.com/huguitozz/Brisa
Depends: libc6 (>= 2.39), libgcc-s1, libssl3t64 | libssl3, libgl1, libx11-6, libxkbcommon0, libgtk-3-0t64 | libgtk-3-0, libappindicator3-1, libdbus-1-3, libxdo3
Recommends: xdg-desktop-portal, ca-certificates
Description: Correo IMAP y documentos locales para el escritorio
 Aplicación nativa en Rust con almacenamiento SQLite por usuario.
CONTROL
dpkg-deb --root-owner-group -Zxz --build "$pkg" "$out/brisa_${version}_amd64.deb"
