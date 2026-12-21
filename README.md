<p align="center"><img src="assets/brisa.png" width="80" alt="Logo de Brisa"></p>
<h1 align="center">Brisa</h1>
<p align="center">Correo y documentos locales para Windows y Linux · Rust · SQLite</p>

## Descargar Brisa 1.5.1

| Sistema x64 | Descarga | Instalación |
| --- | --- | --- |
| Windows | [Instalador EXE](https://github.com/huguitozz/Brisa/raw/refs/heads/main/downloads/v1.5.1/Brisa-Instalar-x64.exe) | Abre el asistente y busca Brisa en Inicio. La instalación es por usuario. El instalador carece de firma digital. |
| Ubuntu 24.04 o Debian 13 | [Paquete DEB](https://github.com/huguitozz/Brisa/raw/refs/heads/main/downloads/v1.5.1/brisa_1.5.1_amd64.deb) | Abre el paquete o ejecuta `sudo apt install ./brisa_1.5.1_amd64.deb` desde Descargas. |
| Arch, Fedora y otros Linux compatibles | [Archivo TAR.XZ](https://github.com/huguitozz/Brisa/raw/refs/heads/main/downloads/v1.5.1/brisa-1.5.1-linux-x86_64.tar.xz) | Extrae el archivo, entra en la carpeta `brisa` y ejecuta `./instalar-linux.sh` sin sudo. |

Linux requiere glibc 2.39 o posterior, OpenSSL 3 y un entorno gráfico con OpenGL. Para verificar una descarga compara su [SHA-256](downloads/v1.5.1/SHA256SUMS) con el resultado de `Get-FileHash .\Brisa-Instalar-x64.exe` en PowerShell o `sha256sum nombre-del-archivo` en Linux.

## Novedades en desarrollo

- **Buscador de correo con filtros**: busca en esta vista o en todas las carpetas (sin la papelera), limita el texto a remitente, asunto, cuerpo o adjuntos, filtra por fecha (hoy, 7 o 30 días, este año), destacados y mensajes con adjuntos, y ordena por fecha, remitente o asunto. Admite operadores como `de:`, `asunto:`, `etiqueta:`, `con:adjunto`, `sin:leer`, `es:destacado` y `despues:2026-01-01`, frases entre comillas y búsqueda sin acentos. La selección de mensajes se conserva al filtrar.
- **Documentos paginados**: el editor muestra hojas A4 separadas con su número de página, como saldrán al exportar, en vez de una hoja infinita. El texto fluye de página en página, hay **Salto de página** manual (se respeta en PDF y DOCX), zoom de la hoja y contador de páginas y tiempo de lectura.
- **Corrector ortográfico sin conexión**: subraya las palabras no reconocidas y ofrece sugerencias e ignorar por documento. El panel **Corrector** permite poner el idioma de cada documento: español, English, català, euskara, français o Deutsch. Los diccionarios Hunspell van incluidos (ver `dicts/README.md` para fuentes y licencias).
- **Plantillas con estructura**: Apuntes, Proyecto y Reunión traen ahora datos iniciales, secciones completas, tablas de seguimiento y tareas marcables, no solo un título y dos encabezados.

## Novedades de la versión 1.5.1

- **Arrastra imágenes directamente al editor**: suelta archivos PNG o JPEG desde el explorador sobre Documentos. También puedes seguir insertándolas con el botón **Imagen**.
- **Mueve las imágenes libremente con el ratón**: arrástralas por la página para colocarlas donde quieras. El botón **Restablecer posición** devuelve la imagen a su sitio. La posición se conserva en el documento y en las exportaciones.
- **72 familias tipográficas incluidas**: además de Liberation Sans, Serif y Mono, el selector ofrece 69 familias de Google Fonts con licencia SIL OFL. Incluye clásicas compatibles con Word como Carlito (Calibri), Caladea (Cambria), Gelasio (Georgia), Tinos (Times New Roman), Arimo (Arial), Cousine y Comic Neue (Comic Sans), además de favoritas de Google Docs como Roboto, Open Sans, Montserrat, Lora, Merriweather, Playfair Display, EB Garamond, Oswald, Raleway, Nunito, Inter, Rubik, Bitter, Source Sans 3 y muchas más. Cada texto conserva su tipografía y el nombre se mantiene al exportar a DOCX.
- **Controles solo para el elemento seleccionado**: el selector de ancho en píxeles de una imagen y los controles de tablas y tareas aparecen únicamente cuando ese elemento está seleccionado, dejando el documento despejado.
- **Deshacer y rehacer**: el botón **Deshacer** retrocede al último cambio del documento; **Rehacer** lo recupera. También se conserva el historial de versiones.
- **Apartado Configuración**: reúne en un solo lugar el modo claro u oscuro, la cuenta y la opción de añadir o conectar correo, la ruta de la base local, la creación de copias de seguridad y la información del editor. **Crear copia** pasa a estar dentro de Configuración.
- **Solo autoguardado**: se retiran el botón Guardar y el atajo Ctrl+S. Los documentos se guardan automáticamente al escribir o modificar imágenes; al volver o cerrar se guardan los cambios pendientes.
- Se conservan las cuentas, los mensajes, los documentos y los formatos existentes. El PDF mantiene las fuentes estándar y aproxima las nuevas tipografías a serif, sans-serif o monoespaciada.

## Novedades de la versión 1.4

- Se retiran los proveedores Outlook, Hotmail, Live y Microsoft 365, que dependen de OAuth y de un Client ID de Microsoft Entra que el instalador no incluye.
- Se eliminan las opciones de Microsoft Entra y el inicio de sesión OAuth. Se conservan Gmail, Yahoo Mail, iCloud Mail, GMX, mail.com, AOL Mail y la configuración manual IMAP/SMTP.
- Las cuentas, los mensajes y los documentos existentes no se modifican.

## Novedades de la versión 1.3

### Correo con formato

La bandeja muestra el nombre del remitente y abrevia los nombres largos con puntos suspensivos. Pasa el puntero por encima para consultar la dirección completa. Al abrir un mensaje puedes alternar entre **Con formato** y **Texto plano**.

![Correo de prueba con estilos e imagen integrada](assets/correo.png)

Brisa conserva el HTML al descargar mensajes por IMAP y al importar EML o MBOX. El visor nativo interpreta estilos básicos, imágenes PNG y JPEG, enlaces y botones. No ejecuta scripts. Las columnas de las tablas se muestran en vertical. Pulsa **Cargar imágenes externas** solo si confías en el remitente, ya que el servidor podría registrar la apertura.

**¿Vienes de la versión 1.2?** Conecta tu cuenta, abre un mensaje antiguo y pulsa **Recuperar formato original**. Brisa busca una coincidencia única en INBOX mediante las cabeceras, el texto y los identificadores registrados. Si la encuentra, añade la versión HTML sin cambiar el estado del mensaje. Si el original se eliminó, carece de HTML o hay coincidencias ambiguas, seguirás viendo el texto guardado.

### Documentos

Abre una plantilla o documento pulsando en cualquier parte de la tarjeta o fila. Los botones de favoritos y opciones conservan su propia función.

![Editor con una tabla, tareas e imagen en una sesión de prueba](assets/editor.png)

- Selecciona texto para elegir entre 72 familias de letra, seis niveles de encabezados, tamaños, colores, resaltado, subíndice y superíndice.
- Ajusta la alineación del bloque y el interlineado del párrafo. Añade viñetas o numeración.
- Inserta tablas editables, imágenes locales redimensionables y tareas marcables. Pulsa Intro en una tarea para añadir otra. Mueve los elementos con las flechas.
- Arrastra PNG o JPEG directamente al documento y mueve las imágenes libremente con el ratón.
- Pulsa **Deshacer** para retroceder al último cambio o **Rehacer** para recuperarlo. Los controles de ancho de imagen, tablas y tareas aparecen solo al seleccionar cada elemento.
- Consulta el recuento de palabras y caracteres, el historial y el estado del autoguardado. No hay guardado manual: los cambios se guardan solos.

Las capturas usan datos de prueba. Los instaladores se entregan vacíos.

## Primer inicio

![Pantalla de bienvenida de Brisa en Linux](assets/bienvenida.png)

Escribe tu dirección y pulsa **Continuar**. Brisa detecta el proveedor por el dominio. Para dominios propios, elige el servicio o introduce los servidores manualmente. También puedes crear un buzón local. La instalación empieza vacía.

- **Gmail, Yahoo, AOL e iCloud** usan contraseñas de aplicación cuando la cuenta las admite.
- **GMX, mail.com y otros proveedores compatibles** requieren acceso IMAP y SMTP habilitado.
- **Configuración manual** permite indicar los servidores IMAP y SMTP de cualquier proveedor que admita contraseña de aplicación.
- **Outlook, Hotmail, Live y Microsoft 365 no están disponibles**: requieren OAuth y no hay un Client ID de Microsoft Entra incluido.

Consulta la [guía de configuración por proveedor y migración](Guia-Brisa.txt) antes de conectar tu cuenta.

## Cómo se actualiza la bandeja

1. La primera conexión de cada cuenta importa hasta los **100 mensajes más recientes** de INBOX.
2. Mientras Brisa esté abierta y conectada, revisa el correo **cada dos minutos**. También puedes pulsar **Actualizar**.
3. Al volver a abrir Brisa, pulsa **Conectar cuenta**. Brisa recuerda el último identificador procesado y recupera todos los mensajes nuevos, aunque superen los 100. Las credenciales solo duran la sesión.

Se omiten los mensajes de más de 12 MiB. El estado de lectura se importa al recibir el correo. Los cambios de lectura, las etiquetas y el borrado se quedan en el equipo. La aplicación no replica otras carpetas del servidor.

## Documentos y datos

El editor funciona sin conexión, conserva versiones y exporta a DOCX, HTML, TXT y PDF con formato. Las tablas de Word admiten celdas simples. El PDF utiliza fuentes estándar y sustituye los caracteres que quedan fuera de WinAnsi. El formato complejo de los documentos importados puede variar. Conserva los originales. Puedes alternar el modo claro y oscuro y gestionar la cuenta y las copias desde **Configuración**.

Usa **Configuración > Crear copia de seguridad** antes de actualizar y cierra Brisa al instalar. Los perfiles comparten la base local. Tanto esta como las copias contienen mensajes y documentos sin cifrar. La desinstalación conserva tus datos.

| Sistema | Base de datos |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Brisa\datos\brisa.sqlite` |
| Linux | `$XDG_DATA_HOME/brisa/brisa.sqlite` o `~/.local/share/brisa/brisa.sqlite` |

[Descargas de la versión anterior (1.5.0)](downloads/v1.5.0)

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
