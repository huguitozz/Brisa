# Diccionarios del corrector ortográfico

Archivos Hunspell (`.aff` + `.dic`) incluidos en Brisa para corregir sin
conexión. Se cargan solo cuando se usa cada idioma. Proceden de los paquetes
`dictionary-*` del proyecto [wooorm/dictionaries](https://github.com/wooorm/dictionaries),
que a su vez recopila los diccionarios de LibreOffice y sus autores originales.

| Archivo | Idioma | Paquete | Licencia |
| --- | --- | --- | --- |
| `es.aff` / `es.dic` | Español | dictionary-es 4.0.0 | GPL-3.0 OR LGPL-3.0 OR MPL-1.1 (`es.license.txt`) |
| `en.aff` / `en.dic` | English | dictionary-en 4.0.0 | MIT AND BSD (`en.license.txt`) |
| `ca.aff` / `ca.dic` | Català | dictionary-ca 3.0.0 | GPL-2.0 OR LGPL-2.1 (`ca.license.txt`) |
| `eu.aff` / `eu.dic` | Euskara | dictionary-eu 4.0.0 | GPL-2.0 |
| `fr.aff` / `fr.dic` | Français | dictionary-fr 3.0.0 | MPL-2.0 (`fr.license.txt`) |
| `de.aff` / `de.dic` | Deutsch | dictionary-de 3.0.0 | GPL-2.0 OR GPL-3.0 (`de.license.txt`) |

El motor de corrección es la crate `spellbook` (MPL-2.0), compatible con el
formato Hunspell. Los textos de licencia que acompañan a cada diccionario se
conservan junto a los archivos, en `<idioma>.license.txt`.
