<p align="center"><img src="assets/brisa.png" width="80" alt="Logo de Brisa"></p>
<h1 align="center">Brisa</h1>
<p align="center">Correo y documentos locales para Windows y Linux · Rust · SQLite</p>

## Descargar Brisa 1.6.13

[Todos los instaladores y sumas de verificación](https://github.com/huguitozz/Brisa/releases/tag/v1.6.13)

| Sistema x64 | Descarga | Instalación |
| --- | --- | --- |
| Windows | [Descargar instalador EXE (64 bits)](https://github.com/huguitozz/Brisa/releases/download/v1.6.13/Brisa-Instalar-x64.exe) | Abre el archivo descargado y sigue el asistente de instalación. Instalación por usuario, sin firma digital. |
| Ubuntu 24.04 o Debian 13 | [Descargador Linux](https://raw.githubusercontent.com/huguitozz/Brisa/main/downloads/v1.6.13/instalar-brisa-linux.sh) | `bash instalar-brisa-linux.sh --deb`, después `sudo apt install ./brisa_1.6.13_amd64.deb`. |
| Arch, Fedora y otros Linux compatibles | [Instalador Linux](https://raw.githubusercontent.com/huguitozz/Brisa/main/downloads/v1.6.13/instalar-brisa-linux.sh) | `bash instalar-brisa-linux.sh` (sin sudo). Usa `--descargar` si solo quieres guardar el TAR.XZ. |

El instalador de Windows se descarga completo desde Releases. Los descargadores de respaldo ([Windows PowerShell](https://raw.githubusercontent.com/huguitozz/Brisa/main/downloads/v1.6.13/descargar-brisa-windows.ps1) y Linux) reconstruyen el paquete de tres partes y verifican su SHA-256 antes de copiarlo o instalarlo. Las partes están en [downloads/v1.6.13/chunks](downloads/v1.6.13/chunks).

Linux requiere glibc 2.39 o posterior, OpenSSL 3, D-Bus y un entorno gráfico con OpenGL (Wayland o X11). El paquete DEB declara estas dependencias; en el TAR.XZ deben estar instaladas en el sistema. Para verificar una descarga compara su [SHA-256](downloads/v1.6.13/SHA256SUMS) con el resultado de `Get-FileHash .\Brisa-Instalar-x64.exe` en PowerShell o `sha256sum nombre-del-archivo` en Linux.

## Novedades de la versión 1.6.13

- **Documentos**. Usa el selector de página para desplazarte por un texto largo. En **Insertar** encontrarás tablas, imágenes, tareas, saltos, índices y bibliografías. **Herramientas** reúne el esquema, los comentarios, las referencias, los márgenes y el corrector.
- **Formato**. Copia el estilo de un fragmento y aplícalo a otro bloque. Puedes ajustar el tamaño de letra de píxel en píxel y cambiar el color con la paleta. Intro continúa las listas cuando el seguimiento de cambios está desactivado.
- **Biblioteca**. Nuevas tarjetas de plantillas, recuento por pestañas y selección de todos los documentos que coinciden con los filtros.
- **Correo**. Filtros plegables, contador de adjuntos y botón para cambiar el estado de lectura sin abrir el mensaje.

## Novedades de la versión 1.6.12

En Linux el inicio en bandeja funciona en segundo plano desde el arranque. Si Waybar tarda en iniciarse, Brisa vuelve a buscar la bandeja durante un minuto antes de abrir la ventana. Al iniciar sesión, espera unos segundos para acceder al llavero y reintenta los fallos de conexión IMAP.

## Novedades de la versión 1.6.11

En Omarchy, Super+W envía Brisa a la bandeja cuando está activada esa opción y XWayland está disponible. Con Ctrl+Q o Configuración → Salir de Brisa se cierra por completo. Si no se puede ocultar la ventana, se respeta el cierre del sistema.

## Novedades de la versión 1.6.10

IMAP descarga en lotes y muestra los cambios de Recibidos antes de terminar el resto de carpetas. Los borrados antiguos que perdieron su referencia se cancelan sin borrar en el servidor. Revisa la papelera antes de volver a confirmarlos. Documentos mide las líneas para paginar y sigue al cursor con las flechas, Re Pág y Av Pág.

## Novedades de la versión 1.6.9

Inicio de sesión opcional y arranque en bandeja. Brisa busca actualizaciones al abrir y cada seis horas. Descarga y comprueba el SHA-256 antes de instalar al salir en Windows y Linux de usuario. Para DEB, abre el paquete descargado con el gestor del sistema. Puedes desactivar las actualizaciones automáticas en Configuración.

## Novedades de la versión 1.6.8

Redacción visual con formato y listas, CC y CCO plegables, más espacio para el mensaje y desplazamiento sin barra en Documentos.

## Novedades de la versión 1.6.7

- **Vaciar spam** traslada los mensajes a la papelera de cada cuenta. **Vaciar papelera** solicita el borrado definitivo. La confirmación indica cuántos mensajes locales hay por cuenta e incluye los ocultos por filtros. Se omiten mensajes pendientes de mover o sin identificación remota segura. La eliminación remota en bloque requiere UIDPLUS.
- **Adjuntos** con tarjetas azules, extensión, nombre, tamaño, vista previa y descarga. Las acciones secundarias se agrupan en **•••**.

![Lector de correo con dos adjuntos de prueba](assets/adjuntos-167.jpg)

## Novedades de la versión 1.6.6

Corregido el doble entrecomillado de los destinos IMAP al mover correos. Si Gmail rechazaba movimientos a la papelera, pulsa **Actualizar todo** para reintentarlos. No hace falta eliminar la cuenta ni vaciar la papelera.

## Novedades de la versión 1.6.5

Azul uniforme en claro y oscuro, sin degradados multicolor ni reflejos superpuestos. Los controles mantienen su tamaño al pasar el cursor. Se conserva el ajuste de transparencia del fondo.

![Correo oscuro y Documentos claro](assets/azul-165.jpg)

## Novedades de la versión 1.6.4

- Transparencia de ventana real en escritorios compatibles. En **Configuración → Transparencia del fondo** puedes ajustar el fondo de 0 % (opaco) a 75 %. El valor inicial es 50 %. Los paneles tienen un tinte adicional para facilitar la lectura. El texto y los iconos conservan su opacidad.
- El desenfoque depende del compositor del escritorio. El modo de contraste alto desactiva la transparencia.

![La misma ventana de Brisa sobre fondos azul y rojo en Linux](assets/transparencia-164.jpg)

## Novedades de la versión 1.6.3
 
- Diseño de cristal en la cabecera, navegación y paneles con degradados, transparencias y reflejos animados. El modo de alto contraste conserva superficies opacas.

- Los movimientos sin identificador se reintentan tras descargar las carpetas. Brisa reconoce movimientos ya reflejados en destino y operaciones exclusivamente locales de mensajes importados. Si falta una correspondencia segura, **Revisar movimiento** permite consultar el asunto y cancelar solo ese reintento sin borrar el correo.
- Recientes, Destacados y Papelera conservan la posición de la cabecera. La transición de opacidad se aplica únicamente a los resultados.

![Correo en modo oscuro](assets/correo-163.jpg)

![Documentos en modo oscuro](assets/documentos-163.jpg)

## Novedades de la versión 1.6.2

- **Actualizar todo** o Ctrl+R solicita todas las cuentas conectadas y sus carpetas seleccionables, incluidas las vistas virtuales. Un mismo mensaje puede figurar en varias carpetas. Los errores conservan su operación pendiente y muestran el motivo.
- Se recupera el HTML disponible de correos antiguos durante la sincronización o al abrirlos. Los mensajes enviados solo como texto se mantienen en texto. El visor nativo simplifica estilos complejos.
- En **Configuración** puedes conectar o eliminar cuentas locales y desactivar las imágenes externas, activadas de forma predeterminada. Cargarlas puede revelar la apertura al remitente. Las excepciones de confianza siguen vigentes.
- Documentos actualiza la lista local automáticamente. Hay acceso directo a la papelera y confirmación para vaciarla, incluidos los historiales.
- El comprobador usa también el archivo de versión del repositorio cuando GitHub Releases no está disponible. Quienes tengan 1.6.1 deben instalar esta actualización manualmente.

## Novedades de la versión 1.6.1

- Corrige el arranque en Arch Linux/Omarchy y otros escritorios sin `libxdo.so.3` ni AppIndicator.
- La bandeja en Linux utiliza StatusNotifierItem por D-Bus, compatible con paneles como Waybar y KDE. Si el panel no ofrece bandeja, la aplicación sigue funcionando y cerrar la ventana sale normalmente.
- El instalador TAR.XZ comprueba las bibliotecas necesarias y muestra las que faltan antes de reemplazar la aplicación. La corrección conserva los datos y las funciones de la versión 1.6.0.

## Novedades de la versión 1.6.0

La versión 1.6.0 aplica los tres bloques completos: correo, documentos y general.

### Correo

- **Sincronización IMAP bidireccional**: Brisa descubre las carpetas del servidor (Recibidos, Enviados, Borradores, Archivados, Spam, Papelera y personalizadas), refleja leído/destacado/respondido/etiquetas y sube movimientos, borrados, borradores y enviados. La primera pasada importa hasta 100 mensajes recientes por carpeta y las siguientes hasta 1000 nuevos por carpeta; se omiten mensajes de más de 12 MiB. Los cambios sin conexión quedan en una cola local y se reintentan.
- **Sesión segura y OAuth**: si marcas recordar sesión, la contraseña o los tokens viven solo en el llavero del sistema (Windows Credential Manager o Secret Service en Linux), nunca en SQLite. OAuth 2.0 con PKCE está disponible para Gmail, Microsoft y Yahoo/AOL, pero Brisa no incluye Client IDs ajenos: registra tu propia aplicación de escritorio y pega su Client ID público. Outlook/Hotmail/Live/Microsoft 365 vuelven como proveedor con ese requisito.
- **Redacción completa**: Para/CC/CCO, responder, responder a todos y reenviar, firma, nombre visible, Reply-To, contactos con autocompletado, plantillas de correo, formato sencillo, vista previa y autoguardado de borradores.
- **Organización**: hilos agrupados, bandeja unificada de todas las cuentas, etiquetas, búsquedas guardadas, reglas por remitente/destinatario/asunto/cuerpo/etiqueta/adjuntos, posponer, recordatorio si no responden, enviar más tarde y deshacer envío.
- **Escritorio y atajos**: notificaciones del sistema, icono en la bandeja con contador de no leídos, cerrar a la bandeja y atajos (C redactar, J/K navegar, Enter abrir, E archivar, U leído/no leído, S destacar, R/A/F responder/responder a todos/reenviar, Supr papelera, Ctrl+K buscar). En Linux, la bandeja requiere un panel con StatusNotifierItem y el llavero usa un servicio Secret Service como GNOME Keyring o KWallet.
- **Seguridad visible**: avisos de autenticación SPF/DKIM/DMARC, Reply-To en otro dominio, remitentes que imitan marcas, urgencia con enlaces/adjuntos, punycode y adjuntos peligrosos o con doble extensión. Vista previa segura de imágenes, texto, ZIP y EML sin ejecutar el adjunto; remitentes de confianza pueden cargar imágenes externas automáticamente. Exportación del mensaje como `.eml`. No incluye PGP.
- Se mantiene el **buscador con filtros y operadores** ya publicado en desarrollo: ámbito, campo, fecha, destacados, adjuntos, orden, frases entre comillas y búsqueda sin acentos.

### Documentos

- **Editor paginado completo**: hojas separadas con tamaño A4/A5/Carta/Oficio, orientación, márgenes, encabezado/pie con `{page}`, `{pages}`, `{title}` y `{date}`, numeración arábiga/romana/alfabética y secciones con su propia configuración. El texto fluye entre páginas; la paginación en pantalla es aproximada respecto al PDF final.
- **Buscar/reemplazar y esquema**: mayúsculas, palabra completa y regex en bloques de texto; sustitución literal en tareas y tablas. Esquema por encabezados, índice automático enlazado, enlaces, marcadores, notas al pie, referencias y bibliografía.
- **Comentarios y cambios**: comentarios con respuestas y resolución, control de cambios al teclear, aceptar/rechazar todo y comparación de versiones por líneas desde el historial (50 revisiones por documento).
- **Corrector ampliado**: ortografía sin conexión en español, inglés, catalán, euskera, francés y alemán, diccionario personal global, ignorar por documento y gramática básica (dobles espacios, puntuación, palabra repetida, mayúscula inicial, paréntesis/comillas desbalanceados).
- **Tablas e imágenes**: celdas combinadas con rowspan/colspan, pie de foto y recorte porcentual de imágenes.
- **Biblioteca**: carpetas, etiquetas, búsqueda en todo el texto con índice FTS5, ordenación, propiedades, duplicar, plantillas personalizadas, selección múltiple y exportación múltiple, papelera con borrado permanente confirmado.
- **Formatos**: exporta e importa DOCX, ODT y Markdown además de PDF, HTML y TXT. El PDF incrusta las fuentes TrueType usadas con texto buscable y enlaces externos; al incrustar la fuente completa, algunos PDF pueden crecer. DOCX conserva página/secciones, encabezado/pie, enlaces, notas, comentarios, cambios y tablas combinadas con aproximaciones al importar; ODT/Markdown conservan estructura y contenido, pero no toda la configuración de página ni comentarios/referencias.

### General

- **Copia cifrada y restauración**: copia con contraseña (Argon2id + XChaCha20-Poly1305) y restauración preparada que se aplica al reiniciar, validando integridad y guardando la base anterior como copia previa. La copia sin cifrar sigue disponible; trátala como tus datos.
- **Recuperación y mantenimiento**: aviso si Brisa se cerró de forma inesperada, registro local corto sin credenciales ni contenido, comprobación de integridad, poda de historial, reconstrucción de índices FTS5 y compactación de la base.
- **Actualizaciones**: comprobación manual contra las releases de GitHub y descarga del asset de tu plataforma en el navegador. No se instala automáticamente; verifica firma o suma cuando la release la publique. El instalador firmado depende del proceso de publicación, no de la app.
- **Accesibilidad e idiomas**: escala de interfaz 80–160 %, contraste alto, atajos globales (Ctrl+1 correo, Ctrl+2 documentos, Ctrl+F buscar, Ctrl+, configuración, Ctrl+S guardar, F1 ayuda) e idioma de interfaz español/català/English en cabecera y configuración; el resto de pantallas sigue en español de momento.
- Índices FTS5 para documentos y correo, pensados para bibliotecas y buzones grandes.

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
- **Outlook, Hotmail, Live y Microsoft 365** usan OAuth: registra tu propia aplicación de escritorio en Microsoft Entra y pega su Client ID público; Brisa no incluye Client IDs ajenos ni secretos.

Consulta la [guía de configuración por proveedor y migración](Guia-Brisa.txt) antes de conectar tu cuenta.

## Cómo se actualiza la bandeja

1. La primera conexión descubre las carpetas del servidor e importa hasta **100 mensajes recientes por carpeta**.
2. Mientras Brisa esté abierta y conectada, revisa el correo **cada dos minutos** y sube los cambios locales pendientes. También puedes pulsar **Actualizar**.
3. Si recordaste la sesión, las credenciales se recuperan del llavero del sistema; si no, pulsa **Conectar cuenta** al volver a abrir Brisa.

Se omiten los mensajes de más de 12 MiB. Leído, destacado, respondido, etiquetas, movimientos, borradores, enviados y borrados se sincronizan por IMAP; sin conexión quedan en cola local con reintentos.

## Documentos y datos

El editor funciona sin conexión, conserva 50 versiones por documento y exporta/importa DOCX, ODT y Markdown además de PDF, HTML y TXT. El PDF incrusta las fuentes TrueType usadas y mantiene texto buscable y enlaces externos. El formato complejo importado puede variar; conserva los originales. Desde **Configuración** gestionas apariencia, idioma, escala, contraste, cuenta, copias cifradas o sin cifrar, restauración, registro, mantenimiento y actualizaciones.

Usa **Configuración** para crear una copia cifrada con contraseña antes de actualizar y cierra Brisa al instalar. La base local y la copia sin cifrar contienen mensajes y documentos sin cifrar; las credenciales recordadas viven en el llavero del sistema, no en la base. La desinstalación conserva tus datos.

| Sistema | Base de datos |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Brisa\datos\brisa.sqlite` |
| Linux | `$XDG_DATA_HOME/brisa/brisa.sqlite` o `~/.local/share/brisa/brisa.sqlite` |

[Descargas de la versión anterior (1.5.1)](downloads/v1.5.1)

## Compilar

Usa Rust 1.88 o posterior con Cargo y un compilador de C. En Linux instala también pkg-config y las cabeceras de OpenSSL y D-Bus (por ejemplo `libdbus-1-dev libssl-dev` en Debian/Ubuntu). La bandeja utiliza D-Bus directamente y prescinde de GTK, AppIndicator y libxdo.

```sh
cargo test --locked
cargo build --release --locked
```

Para generar los paquetes Linux desde Linux x86_64 instala dpkg, tar y xz, y ejecuta `sh packaging/linux.sh`. Para compilar Windows desde Linux instala MinGW-w64 con windres y NSIS 3 con soporte Unicode.

```sh
rustup target add x86_64-pc-windows-gnu
cargo build --locked --release --target x86_64-pc-windows-gnu
makensis -INPUTCHARSET UTF8 instalar.nsi
```

[Avisos de terceros](TERCEROS.txt) · [Licencia de las fuentes](fonts/LICENSE.txt)
