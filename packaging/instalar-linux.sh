#!/bin/sh
set -eu
cd "$(dirname "$0")"
base="$HOME/.local"
apps="$base/share/applications"
icons="$base/share/icons/hicolor/256x256/apps"
if [ "${1:-}" = "--desinstalar" ]; then
    rm -f "$base/bin/brisa" "$apps/brisa.desktop" "$icons/brisa.png"
    rm -f "${XDG_CONFIG_HOME:-$HOME/.config}/autostart/brisa.desktop"
    hypr="${XDG_CONFIG_HOME:-$HOME/.config}/hypr/autostart.conf"
    if [ -f "$hypr" ] && [ ! -L "$hypr" ] && grep -q " # Brisa --autostart$" "$hypr"; then sed -i "/ # Brisa --autostart$/d" "$hypr"; fi
    echo "Brisa desinstalada. Se conservan tus datos."
    exit 0
fi
if command -v ldd >/dev/null 2>&1; then
    deps=$(ldd bin/brisa 2>&1) || { printf '%s\n' "$deps" >&2; exit 1; }
    if printf '%s\n' "$deps" | grep -q 'not found'; then
        printf '%s\n' "No se puede iniciar Brisa. Faltan estas bibliotecas del sistema:" >&2
        printf '%s\n' "$deps" | grep 'not found' >&2
        echo "Instálalas con el gestor de paquetes de tu distribución y vuelve a ejecutar este instalador." >&2
        exit 1
    fi
fi
install -Dm755 bin/brisa "$base/bin/brisa"
install -Dm644 share/icons/hicolor/256x256/apps/brisa.png "$icons/brisa.png"
mkdir -p "$apps"
while IFS= read -r line; do
    case "$line" in
      Exec=*) printf 'Exec="%s/bin/brisa"\n' "$base";;
      *) printf '%s\n' "$line";;
    esac
done <share/applications/brisa.desktop > "$apps/brisa.desktop"
echo "Brisa instalada en $base/bin/brisa. Busca Brisa en el menú de aplicaciones."
