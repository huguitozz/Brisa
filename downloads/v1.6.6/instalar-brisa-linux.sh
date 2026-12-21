#!/bin/sh
set -eu
base='https://raw.githubusercontent.com/huguitozz/Brisa/main/downloads/v1.6.6/chunks'
case "${1:-}" in
  ""|--descargar)
    file=brisa-1.6.6-linux-x86_64.tar.xz
    expected=4e9a29331185e0fcf46f0d9eb2a91604e20cc163b71cee988f6dd76d76a83a55;;
  --deb)
    file=brisa_1.6.6_amd64.deb
    expected=edc8bfda69f512472343905ebf6fd31f8bcd9d6b9732280d1038e03fa404bd05;;
  *) echo "Uso: $0 [--descargar|--deb]" >&2; exit 2;;
esac
for cmd in curl sha256sum tar; do command -v "$cmd" >/dev/null || { echo "Falta $cmd" >&2; exit 1; }; done
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM
for part in 00 01 02; do
    echo "Descargando Brisa 1.6.6: parte $part..."
    curl -fLSs --retry 2 -o "$tmp/part$part" "$base/$file.part$part"
done
cat "$tmp"/part00 "$tmp"/part01 "$tmp"/part02 > "$tmp/$file"
printf '%s  %s\n' "$expected" "$tmp/$file" | sha256sum -c -
case "${1:-}" in
  --descargar|--deb)
    cp "$tmp/$file" "./$file"
    echo "Descarga verificada: $file"
    if [ "$1" = "--deb" ]; then echo "Instala con: sudo apt install ./$file"; fi;;
  *)
    tar -xJf "$tmp/$file" -C "$tmp"
    sh "$tmp/brisa/instalar-linux.sh";;
esac
