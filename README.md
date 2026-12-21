<p align="center"><img src="assets/brisa.png" width="80" alt="Logo de Brisa"></p>
<h1 align="center">Brisa</h1>
<p align="center">Correo y documentos locales para Windows y Linux · Rust · SQLite</p>

## Descargar Brisa 1.2.0

| Sistema x64 | Descarga | Instalación |
| --- | --- | --- |
| Windows | [Instalador EXE](https://github.com/huguitozz/Brisa/raw/refs/heads/main/downloads/v1.2.0/Brisa-Instalar-x64.exe) | Abre el asistente y busca Brisa en Inicio. El instalador se instala para tu usuario y carece de firma digital. |
| Ubuntu 24.04 o Debian 13 | [Paquete DEB](https://github.com/huguitozz/Brisa/raw/refs/heads/main/downloads/v1.2.0/brisa_1.2.0_amd64.deb) | Abre el paquete o ejecuta `sudo apt install ./brisa_1.2.0_amd64.deb` desde Descargas. |
| Arch, Fedora y otros Linux compatibles | [Archivo TAR.XZ](https://github.com/huguitozz/Brisa/raw/refs/heads/main/downloads/v1.2.0/brisa-1.2.0-linux-x86_64.tar.xz) | Extrae el archivo, entra en la carpeta `brisa` y ejecuta `./instalar-linux.sh` sin sudo. |

Linux requiere glibc 2.39 o posterior, OpenSSL 3 y un entorno gráfico con OpenGL. Para verificar una descarga compara su [SHA-256](downloads/v1.2.0/SHA256SUMS) con el resultado de `Get-FileHash .\Brisa-Instalar-x64.exe` en PowerShell o `sha256sum nombre-del-archivo` en Linux.

## Primer inicio

![Pantalla de bienvenida de Brisa en Linux](assets/bienvenida.png)

Escribe tu dirección y pulsa **Continuar**. Brisa detecta el proveedor por el dominio. Para dominios propios, elige el servicio o introduce los servidores manualmente. También puedes crear un buzón local. La instalación empieza vacía.

- **Gmail, Yahoo, AOL e iCloud** usan contraseñas de aplicación cuando la cuenta las admite.
- **Outlook, Hotmail, Live y Microsoft 365** usan OAuth en el navegador. Necesitas un ID público de cliente de Microsoft Entra. El instalador no incluye uno.
- **GMX, mail.com y otros proveedores** requieren acceso IMAP y SMTP habilitado.

Consulta la [guía de configuración por proveedor y migración](Guia-Brisa.txt) antes de conectar tu cuenta.

## Cómo se actualiza la bandeja

1. La primera conexión de cada cuenta importa hasta los **100 mensajes más recientes** de INBOX.
2. Mientras Brisa esté abierta y conectada, revisa el correo **cada dos minutos**. También puedes pulsar **Actualizar**.
3. Al volver a abrir Brisa, pulsa **Conectar cuenta**. Brisa recuerda el último identificador procesado y recupera todos los mensajes nuevos, aunque superen los 100. Las credenciales y los tokens solo duran la sesión.

Se omiten los mensajes de más de 12 MiB. El estado de lectura se importa al recibir el correo. Los cambios de lectura, las etiquetas y el borrado se quedan en el equipo. La aplicación no replica otras carpetas del servidor.

## Documentos y datos

El editor funciona sin conexión, conserva versiones y exporta a DOCX, HTML, TXT y PDF de texto. El formato complejo de los documentos importados puede variar. Conserva los originales. Puedes alternar el modo claro y oscuro.

Usa **Crear copia** antes de actualizar y cierra Brisa al instalar. Los perfiles comparten la base local. Tanto esta como las copias contienen mensajes y documentos sin cifrar. La desinstalación conserva tus datos.

| Sistema | Base de datos |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Brisa\datos\brisa.sqlite` |
| Linux | `$XDG_DATA_HOME/brisa/brisa.sqlite` o `~/.local/share/brisa/brisa.sqlite` |

## Compilar

Usa Rust 1.88 o posterior con Cargo y un compilador de C. En Linux instala también pkg-config y las cabeceras de OpenSSL.

```sh
cargo test --locked
cargo build --release --locked
```

Para generar ambos paquetes desde Linux x86_64 instala dpkg, tar y xz, y ejecuta `sh packaging/linux.sh`. Para compilar Windows desde Linux instala MinGW-w64 con windres y NSIS 3 con soporte Unicode.

```sh
rustup target add x86_64-pc-windows-gnu
cargo build --locked --release --target x86_64-pc-windows-gnu
makensis -INPUTCHARSET UTF8 instalar.nsi
```

[Avisos de terceros](TERCEROS.txt) · [Licencia de las fuentes](fonts/LICENSE.txt)
