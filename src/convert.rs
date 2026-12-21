//! Conversión local a/desde ODT y Markdown.
//!
//! La entrada es el HTML seguro de Brisa (índice, bibliografía y notas ya
//! expandidos) o su HTML nativo; la salida de importación es HTML sencillo
//! que el editor nativo sabe abrir. No se cargan recursos externos: las
//! imágenes solo viajan incrustadas en base64 o dentro del paquete ODT.

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use regex::Regex;
use std::io::{Cursor, Read, Write};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::FileOptions};

const MAX: usize = 16 * 1024 * 1024;

fn esc(s: &str) -> String {
    html_escape::encode_text(s).into_owned()
}
fn esc_attr(s: &str) -> String {
    html_escape::encode_double_quoted_attribute(s).into_owned()
}
fn decode(s: &str) -> String {
    html_escape::decode_html_entities(s).into_owned()
}
fn strip_tags(s: &str) -> String {
    decode(&Regex::new(r"(?s)<[^>]*>").unwrap().replace_all(s, ""))
}
fn clean_html(html: &str) -> String {
    let without_comments = Regex::new(r"(?s)<!--.*?-->")
        .unwrap()
        .replace_all(html, "");
    without_comments.into_owned()
}
fn attr(tag: &str, name: &str) -> Option<String> {
    Regex::new(&format!(r#"(?i)\b{}="([^"]*)""#, regex::escape(name)))
        .unwrap()
        .captures(tag)
        .map(|c| decode(&c[1]))
}
fn setup_of(html: &str) -> crate::canvas::PageSetup {
    for marker in ["<!--brisa-page:", "<!--brisa-meta:"] {
        if let Some(rest) = html.split(marker).nth(1) {
            if let Some((encoded, _)) = rest.split_once("-->") {
                if let Ok(bytes) = B64.decode(encoded.trim()) {
                    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                        let setup = if marker.contains("page") {
                            &value
                        } else {
                            &value["setup"]
                        };
                        return crate::canvas::PageSetup::from_json_public(setup);
                    }
                }
            }
        }
    }
    Default::default()
}

// ---------------------------------------------------------------- Markdown

fn md_inline(html: &str, footnotes: &mut Vec<String>) -> String {
    let mut s = html.to_owned();
    // Notas al pie: <sup data-footnote="...">n</sup> -> [^n]
    let footnote_re = Regex::new(r#"(?s)<sup[^>]*data-footnote="([^"]*)"[^>]*>.*?</sup>"#).unwrap();
    s = footnote_re
        .replace_all(&s, |c: &regex::Captures| {
            footnotes.push(decode(&c[1]));
            format!("[^{}]", footnotes.len())
        })
        .into_owned();
    // Imágenes incrustadas o enlazadas.
    let img_re = Regex::new(r#"(?s)<img\b[^>]*>"#).unwrap();
    s = img_re
        .replace_all(&s, |c: &regex::Captures| {
            let tag = &c[0];
            let src = attr(tag, "src").unwrap_or_default();
            let caption = attr(tag, "data-caption").unwrap_or_default();
            if src.is_empty() {
                String::new()
            } else {
                format!("![{}]({})", caption.replace(']', "\\]"), src)
            }
        })
        .into_owned();
    // Enlaces.
    let link_re = Regex::new(r#"(?s)<a\b[^>]*href="([^"]*)"[^>]*>(.*?)</a>"#).unwrap();
    s = link_re
        .replace_all(&s, |c: &regex::Captures| {
            let text = strip_tags(&c[2]);
            let href = decode(&c[1]);
            if text.is_empty() {
                href
            } else {
                format!("[{}]({})", text.replace(']', "\\]"), href)
            }
        })
        .into_owned();
    for (pattern, mark) in [
        (r"(?s)<(?:strong|b)>(.*?)</(?:strong|b)>", "**"),
        (r"(?s)<(?:em|i)>(.*?)</(?:em|i)>", "*"),
        (r"(?s)<(?:del|s|strike)>(.*?)</(?:del|s|strike)>", "~~"),
        (r"(?s)<code>(.*?)</code>", "`"),
        (r"(?s)<u>(.*?)</u>", "__"),
        (r"(?s)<mark>(.*?)</mark>", "=="),
    ] {
        let re = Regex::new(pattern).unwrap();
        s = re
            .replace_all(&s, |c: &regex::Captures| {
                format!("{mark}{}{mark}", strip_tags(&c[1]))
            })
            .into_owned();
    }
    s = Regex::new(r"(?i)<br\s*/?>")
        .unwrap()
        .replace_all(&s, "  \n")
        .into_owned();
    decode(&Regex::new(r"(?s)<[^>]*>").unwrap().replace_all(&s, ""))
        .trim()
        .to_owned()
}

pub fn markdown_export(html: &str, title: &str) -> String {
    let setup = setup_of(html);
    let html = clean_html(html);
    let mut footnotes: Vec<String> = Vec::new();
    let mut out = String::new();
    if !title.trim().is_empty() {
        out.push_str(&format!(
            "<!-- Brisa · {} · página {} -->\n\n",
            title.trim(),
            setup.size
        ));
    }
    let block_re = Regex::new(
        r"(?s)<(h[1-6]|p|li|blockquote|pre|table|nav|section|hr|img)\b([^>]*)>(.*?)</(?:h[1-6]|p|li|blockquote|pre|table|nav|section)>|<(hr|img)\b([^>]*)/?>",
    )
    .unwrap();
    let mut last = 0usize;
    for capture in block_re.captures_iter(&html) {
        let whole = capture.get(0).unwrap();
        if whole.start() > last {
            let loose = md_inline(&html[last..whole.start()], &mut footnotes);
            if !loose.is_empty() {
                out.push_str(&loose);
                out.push_str("\n\n");
            }
        }
        last = whole.end();
        let tag = capture
            .get(1)
            .or_else(|| capture.get(4))
            .map(|m| m.as_str().to_ascii_lowercase())
            .unwrap_or_default();
        let attrs = capture
            .get(2)
            .or_else(|| capture.get(5))
            .map(|m| m.as_str())
            .unwrap_or_default();
        let inner = capture.get(3).map(|m| m.as_str()).unwrap_or_default();
        match tag.as_str() {
            "hr" => out.push_str("\n---\n\n"),
            "img" => {
                let line = md_inline(whole.as_str(), &mut footnotes);
                if !line.is_empty() {
                    out.push_str(&line);
                    out.push_str("\n\n");
                }
                if let Some(caption) = attr(whole.as_str(), "data-caption") {
                    if !caption.is_empty() {
                        out.push_str(&format!("*{}*\n\n", caption));
                    }
                }
            }
            "table" => {
                let row_re = Regex::new(r"(?s)<tr\b[^>]*>(.*?)</tr>").unwrap();
                let cell_re = Regex::new(r"(?s)<t[dh]\b([^>]*)>(.*?)</t[dh]>").unwrap();
                let mut rows: Vec<Vec<String>> = Vec::new();
                for row in row_re.captures_iter(inner) {
                    let mut cells = Vec::new();
                    for cell in cell_re.captures_iter(&row[1]) {
                        let colspan = attr(&cell[1], "colspan")
                            .and_then(|v| v.parse::<usize>().ok())
                            .unwrap_or(1)
                            .clamp(1, 12);
                        cells.push(
                            md_inline(&cell[2], &mut footnotes).replace('|', "\\|"),
                        );
                        for _ in 1..colspan {
                            cells.push(String::new());
                        }
                    }
                    if !cells.is_empty() {
                        rows.push(cells);
                    }
                }
                if let Some(first) = rows.first() {
                    let width = rows.iter().map(Vec::len).max().unwrap_or(first.len());
                    let render = |row: &Vec<String>| {
                        let mut cells = row.clone();
                        cells.resize(width, String::new());
                        format!("| {} |", cells.join(" | "))
                    };
                    out.push_str(&render(first));
                    out.push('\n');
                    out.push_str(&format!("|{}|\n", " --- |".repeat(width)));
                    for row in &rows[1..] {
                        out.push_str(&render(row));
                        out.push('\n');
                    }
                    out.push('\n');
                }
            }
            "nav" | "section" => {
                // Índice/bibliografía/notas ya expandidos: se vuelcan como
                // bloques normales recorriendo su interior.
                out.push_str(&markdown_export(inner, ""));
            }
            _ if tag.starts_with('h') => {
                let level = tag[1..].parse::<usize>().unwrap_or(1).clamp(1, 6);
                let text = md_inline(inner, &mut footnotes);
                if !text.is_empty() {
                    out.push_str(&format!("{} {}\n\n", "#".repeat(level), text));
                }
            }
            "li" => {
                let text = md_inline(inner, &mut footnotes);
                if !text.is_empty() {
                    out.push_str(&format!("- {text}\n"));
                }
            }
            "blockquote" => {
                for line in md_inline(inner, &mut footnotes).lines() {
                    out.push_str(&format!("> {line}\n"));
                }
                out.push('\n');
            }
            "pre" => {
                out.push_str(&format!("```\n{}\n```\n\n", strip_tags(inner).trim()));
            }
            _ => {
                if attrs.contains("data-task") {
                    let done = attrs.contains("data-task=\"1\"");
                    let text = md_inline(inner, &mut footnotes)
                        .trim_start_matches(['☐', '☑', ' '])
                        .to_owned();
                    out.push_str(&format!("- [{}] {text}\n", if done { "x" } else { " " }));
                } else {
                    let text = md_inline(inner, &mut footnotes);
                    if !text.is_empty() {
                        out.push_str(&text);
                        out.push_str("\n\n");
                    }
                }
            }
        }
    }
    if last < html.len() {
        let loose = md_inline(&html[last..], &mut footnotes);
        if !loose.is_empty() {
            out.push_str(&loose);
            out.push('\n');
        }
    }
    if !footnotes.is_empty() {
        out.push('\n');
        for (index, note) in footnotes.iter().enumerate() {
            out.push_str(&format!("[^{}]: {}\n", index + 1, note));
        }
    }
    // Colapsa más de dos saltos seguidos.
    Regex::new(r"\n{3,}")
        .unwrap()
        .replace_all(out.trim(), "\n\n")
        .into_owned()
        + "\n"
}

fn md_to_html_inline(text: &str, footnotes: &std::collections::HashMap<String, String>) -> String {
    let mut s = esc(text);
    // Código primero para no reinterpretar su interior.
    let code_re = Regex::new(r"`([^`]+)`").unwrap();
    s = code_re.replace_all(&s, "<code>$1</code>").into_owned();
    let img_re = Regex::new(r"!\[([^\]]*)\]\(([^)\s]+)\)").unwrap();
    s = img_re
        .replace_all(&s, |c: &regex::Captures| {
            let src = decode(&c[2]);
            if src.starts_with("data:image/") {
                format!(
                    r#"<img width="600" data-caption="{}" src="{}"/>"#,
                    esc_attr(&decode(&c[1])),
                    esc_attr(&src)
                )
            } else {
                format!("[imagen: {}]", decode(&c[1]))
            }
        })
        .into_owned();
    let link_re = Regex::new(r"\[([^\]]+)\]\(([^)\s]+)\)").unwrap();
    s = link_re
        .replace_all(&s, |c: &regex::Captures| {
            let href = decode(&c[2]);
            if crate::editor::valid_link(&href) {
                format!(r#"<a href="{}">{}</a>"#, esc_attr(&href), &c[1])
            } else {
                c[1].to_string()
            }
        })
        .into_owned();
    let note_re = Regex::new(r"\[\^([^\]]+)\]").unwrap();
    s = note_re
        .replace_all(&s, |c: &regex::Captures| {
            match footnotes.get(&c[1]) {
                Some(note) => format!(
                    r#"<sup data-footnote="{}">{}</sup>"#,
                    esc_attr(note),
                    c[1].trim_start_matches('0')
                ),
                None => c[0].to_string(),
            }
        })
        .into_owned();
    for (pattern, tag) in [
        (r"\*\*([^*]+)\*\*", "strong"),
        (r"__([^_]+)__", "u"),
        (r"~~([^~]+)~~", "del"),
        (r"==([^=]+)==", "mark"),
        (r"\*([^*]+)\*", "em"),
        (r"_([^_]+)_", "em"),
    ] {
        let re = Regex::new(pattern).unwrap();
        s = re
            .replace_all(&s, format!("<{tag}>$1</{tag}>").as_str())
            .into_owned();
    }
    s
}

pub fn markdown_import(text: &str) -> String {
    ensure_len(text);
    let mut footnotes = std::collections::HashMap::new();
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("[^") {
            if let Some((key, note)) = rest.split_once("]:") {
                footnotes.insert(key.trim().to_owned(), note.trim().to_owned());
                continue;
            }
        }
        lines.push(line);
    }
    let mut out = String::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut in_code = false;
    let mut code: Vec<String> = Vec::new();
    let mut table: Vec<Vec<String>> = Vec::new();
    let flush_paragraph = |out: &mut String, paragraph: &mut Vec<String>| {
        if !paragraph.is_empty() {
            out.push_str(&format!(
                "<p>{}</p>",
                md_to_html_inline(&paragraph.join(" "), &footnotes)
            ));
            paragraph.clear();
        }
    };
    let flush_table = |out: &mut String, table: &mut Vec<Vec<String>>| {
        if table.is_empty() {
            return;
        }
        out.push_str("<table>");
        for row in table.drain(..) {
            out.push_str("<tr>");
            for cell in row {
                out.push_str(&format!(
                    "<td>{}</td>",
                    md_to_html_inline(&cell, &footnotes)
                ));
            }
            out.push_str("</tr>");
        }
        out.push_str("</table>");
    };
    for line in lines {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            if in_code {
                out.push_str(&format!("<p>{}</p>", esc(&code.join("\n"))));
                code.clear();
                in_code = false;
            } else {
                flush_paragraph(&mut out, &mut paragraph);
                flush_table(&mut out, &mut table);
                in_code = true;
            }
            continue;
        }
        if in_code {
            code.push(line.to_owned());
            continue;
        }
        if trimmed.starts_with('|') && trimmed.ends_with('|') {
            flush_paragraph(&mut out, &mut paragraph);
            let cells: Vec<String> = trimmed
                .trim_matches('|')
                .split('|')
                .map(|cell| cell.trim().replace("\\|", "|"))
                .collect();
            if cells
                .iter()
                .all(|cell| cell.chars().all(|c| matches!(c, '-' | ':' | ' ')))
            {
                continue;
            }
            table.push(cells);
            continue;
        }
        flush_table(&mut out, &mut table);
        if trimmed.is_empty() {
            flush_paragraph(&mut out, &mut paragraph);
            continue;
        }
        if trimmed == "---" || trimmed == "***" {
            flush_paragraph(&mut out, &mut paragraph);
            out.push_str("<hr>");
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('#') {
            let level = 1 + rest.chars().take_while(|c| *c == '#').count();
            if level <= 6 && rest[level - 1..].starts_with(' ') {
                flush_paragraph(&mut out, &mut paragraph);
                out.push_str(&format!(
                    "<h{level}>{}</h{level}>",
                    md_to_html_inline(rest[level..].trim(), &footnotes)
                ));
                continue;
            }
        }
        if let Some(rest) = trimmed.strip_prefix("> ") {
            flush_paragraph(&mut out, &mut paragraph);
            out.push_str(&format!(
                "<blockquote><p>{}</p></blockquote>",
                md_to_html_inline(rest, &footnotes)
            ));
            continue;
        }
        let task = ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] "]
            .iter()
            .find_map(|prefix| {
                trimmed
                    .strip_prefix(prefix)
                    .map(|rest| (prefix.contains('x') || prefix.contains('X'), rest))
            });
        if let Some((done, rest)) = task {
            flush_paragraph(&mut out, &mut paragraph);
            out.push_str(&format!(
                "<p data-task=\"{}\">{} {}</p>",
                u8::from(done),
                if done { "☑" } else { "☐" },
                md_to_html_inline(rest, &footnotes)
            ));
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            flush_paragraph(&mut out, &mut paragraph);
            out.push_str(&format!(
                "<p>• {}</p>",
                md_to_html_inline(rest, &footnotes)
            ));
            continue;
        }
        // Lista numerada: se conserva el número como texto.
        let numbered = trimmed
            .split_once(". ")
            .filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        if let Some((n, rest)) = numbered {
            flush_paragraph(&mut out, &mut paragraph);
            out.push_str(&format!(
                "<p>{n}. {}</p>",
                md_to_html_inline(rest, &footnotes)
            ));
            continue;
        }
        paragraph.push(trimmed.to_owned());
    }
    if in_code && !code.is_empty() {
        out.push_str(&format!("<p>{}</p>", esc(&code.join("\n"))));
    }
    flush_paragraph(&mut out, &mut paragraph);
    flush_table(&mut out, &mut table);
    if out.is_empty() {
        out.push_str("<p></p>");
    }
    out
}

fn ensure_len(text: &str) {
    // La biblioteca ya limita el archivo; esto evita trabajo absurdo si se
    // llama desde otro sitio.
    debug_assert!(text.len() <= MAX * 2);
}

// --------------------------------------------------------------------- ODT

fn odt_inline(html: &str, pictures: &mut Vec<(String, Vec<u8>)>) -> String {
    let mut s = html.to_owned();
    let img_re = Regex::new(r#"(?s)<img\b[^>]*>"#).unwrap();
    s = img_re
        .replace_all(&s, |c: &regex::Captures| {
            let tag = &c[0];
            let src = attr(tag, "src").unwrap_or_default();
            let Some((kind, encoded)) = src
                .strip_prefix("data:image/png;base64,")
                .map(|e| ("png", e))
                .or_else(|| {
                    src.strip_prefix("data:image/jpeg;base64,")
                        .map(|e| ("jpg", e))
                })
            else {
                return String::new();
            };
            let Ok(bytes) = B64.decode(encoded) else {
                return String::new();
            };
            let name = format!("Pictures/image{}.{}", pictures.len() + 1, kind);
            let width_px = attr(tag, "width")
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(600.)
                .clamp(20., 1200.);
            let caption = attr(tag, "data-caption").unwrap_or_default();
            pictures.push((name.clone(), bytes));
            format!(
                r#"<draw:frame draw:name="Imagen" svg:width="{:.2}cm" svg:height="{:.2}cm"><draw:image xlink:href="{}"/></draw:frame>{}"#,
                width_px * 2.54 / 96.,
                width_px * 2.54 / 96. * 0.66,
                name,
                if caption.is_empty() {
                    String::new()
                } else {
                    format!(" {}", esc(&caption))
                }
            )
        })
        .into_owned();
    let footnote_re = Regex::new(r#"(?s)<sup[^>]*data-footnote="([^"]*)"[^>]*>(.*?)</sup>"#).unwrap();
    s = footnote_re
        .replace_all(&s, |c: &regex::Captures| {
            format!(
                r#"<text:note text:note-class="footnote"><text:note-citation>{}</text:note-citation><text:note-body><text:p>{}</text:p></text:note-body></text:note>"#,
                strip_tags(&c[2]),
                esc(&decode(&c[1]))
            )
        })
        .into_owned();
    let link_re = Regex::new(r#"(?s)<a\b[^>]*href="([^"]*)"[^>]*>(.*?)</a>"#).unwrap();
    s = link_re
        .replace_all(&s, |c: &regex::Captures| {
            let href = decode(&c[1]);
            if crate::editor::valid_link(&href) && !href.starts_with('#') {
                format!(
                    r#"<text:a xlink:href="{}">{}</text:a>"#,
                    esc_attr(&href),
                    esc(&strip_tags(&c[2]))
                )
            } else {
                esc(&strip_tags(&c[2]))
            }
        })
        .into_owned();
    for (pattern, style) in [
        (r"(?s)<(?:strong|b)>(.*?)</(?:strong|b)>", "BrisaBold"),
        (r"(?s)<(?:em|i)>(.*?)</(?:em|i)>", "BrisaItalic"),
        (r"(?s)<(?:del|s|strike)>(.*?)</(?:del|s|strike)>", "BrisaStrike"),
        (r"(?s)<u>(.*?)</u>", "BrisaUnderline"),
        (r"(?s)<mark>(.*?)</mark>", "BrisaMark"),
        (r"(?s)<code>(.*?)</code>", "BrisaCode"),
    ] {
        let re = Regex::new(pattern).unwrap();
        s = re
            .replace_all(&s, |c: &regex::Captures| {
                format!(
                    r#"<text:span text:style-name="{style}">{}</text:span>"#,
                    esc(&strip_tags(&c[1]))
                )
            })
            .into_owned();
    }
    s = Regex::new(r"(?i)<br\s*/?>")
        .unwrap()
        .replace_all(&s, "<text:line-break/>")
        .into_owned();
    // Lo que quede como texto plano se escapa; las etiquetas ODT ya creadas
    // se conservan porque empiezan por text:/draw:.
    let token_re = Regex::new(r"(?s)<(?:text|draw):[^>]*>|</(?:text|draw):[^>]*>|<[^>]*>|[^<]+").unwrap();
    let mut out = String::new();
    for token in token_re.find_iter(&s) {
        let token = token.as_str();
        if token.starts_with("<text:") || token.starts_with("</text:")
            || token.starts_with("<draw:") || token.starts_with("</draw:")
        {
            out.push_str(token);
        } else if token.starts_with('<') {
            // etiqueta HTML residual: fuera
        } else {
            out.push_str(&esc(&decode(token)));
        }
    }
    out.trim().to_owned()
}

pub fn odt_export(html: &str, title: &str) -> Result<Vec<u8>> {
    ensure!(html.len() <= MAX, "El documento supera los 16 MB");
    let setup = setup_of(html);
    let html = clean_html(html);
    let mut pictures: Vec<(String, Vec<u8>)> = Vec::new();
    let mut body = String::new();
    let block_re = Regex::new(
        r"(?s)<(h[1-6]|p|li|blockquote|pre|table|nav|section|hr|img)\b([^>]*)>(.*?)</(?:h[1-6]|p|li|blockquote|pre|table|nav|section)>|<(hr|img)\b([^>]*)/?>",
    )
    .unwrap();
    let mut last = 0usize;
    for capture in block_re.captures_iter(&html) {
        let whole = capture.get(0).unwrap();
        if whole.start() > last {
            let loose = odt_inline(&html[last..whole.start()], &mut pictures);
            if !loose.is_empty() {
                body.push_str(&format!("<text:p>{loose}</text:p>"));
            }
        }
        last = whole.end();
        let tag = capture
            .get(1)
            .or_else(|| capture.get(4))
            .map(|m| m.as_str().to_ascii_lowercase())
            .unwrap_or_default();
        let attrs = capture
            .get(2)
            .or_else(|| capture.get(5))
            .map(|m| m.as_str())
            .unwrap_or_default();
        let inner = capture.get(3).map(|m| m.as_str()).unwrap_or_default();
        match tag.as_str() {
            "hr" => body.push_str(r#"<text:p text:style-name="BrisaPageBreak"/>"#),
            "img" => {
                let line = odt_inline(whole.as_str(), &mut pictures);
                body.push_str(&format!("<text:p>{line}</text:p>"));
            }
            "table" => {
                let row_re = Regex::new(r"(?s)<tr\b[^>]*>(.*?)</tr>").unwrap();
                let cell_re = Regex::new(r"(?s)<t[dh]\b([^>]*)>(.*?)</t[dh]>").unwrap();
                body.push_str(r#"<table:table table:style-name="BrisaTable">"#);
                for row in row_re.captures_iter(inner) {
                    body.push_str("<table:table-row>");
                    for cell in cell_re.captures_iter(&row[1]) {
                        let colspan = attr(&cell[1], "colspan")
                            .and_then(|v| v.parse::<usize>().ok())
                            .unwrap_or(1)
                            .clamp(1, 12);
                        let rowspan = attr(&cell[1], "rowspan")
                            .and_then(|v| v.parse::<usize>().ok())
                            .unwrap_or(1)
                            .clamp(1, 50);
                        body.push_str(&format!(
                            r#"<table:table-cell table:style-name="BrisaCell" table:number-columns-spanned="{colspan}" table:number-rows-spanned="{rowspan}"><text:p>{}</text:p></table:table-cell>"#,
                            odt_inline(&cell[2], &mut pictures)
                        ));
                        for _ in 1..colspan {
                            body.push_str("<table:covered-table-cell/>");
                        }
                    }
                    body.push_str("</table:table-row>");
                }
                body.push_str("</table:table>");
            }
            "nav" | "section" => {
                // Recursión sobre el interior ya expandido.
                let nested = odt_export(inner, "")?;
                let mut zip = ZipArchive::new(Cursor::new(nested))?;
                let mut content = String::new();
                zip.by_name("content.xml")?
                    .take((MAX + 1) as u64)
                    .read_to_string(&mut content)?;
                if let Some(start) = content.find("<office:text>") {
                    if let Some(end) = content.rfind("</office:text>") {
                        body.push_str(&content[start + "<office:text>".len()..end]);
                    }
                }
            }
            _ if tag.starts_with('h') => {
                let level = tag[1..].parse::<usize>().unwrap_or(1).clamp(1, 6);
                body.push_str(&format!(
                    r#"<text:h text:outline-level="{level}">{}</text:h>"#,
                    odt_inline(inner, &mut pictures)
                ));
            }
            "li" => {
                body.push_str(&format!(
                    "<text:list><text:list-item><text:p>{}</text:p></text:list-item></text:list>",
                    odt_inline(inner, &mut pictures)
                ));
            }
            "blockquote" => {
                body.push_str(&format!(
                    r#"<text:p text:style-name="BrisaQuote">{}</text:p>"#,
                    odt_inline(inner, &mut pictures)
                ));
            }
            "pre" => {
                body.push_str(&format!(
                    r#"<text:p text:style-name="BrisaCodeP">{}</text:p>"#,
                    esc(strip_tags(inner).trim())
                ));
            }
            _ => {
                if attrs.contains("data-task") {
                    let done = attrs.contains("data-task=\"1\"");
                    let text = odt_inline(inner, &mut pictures);
                    body.push_str(&format!(
                        "<text:p>{} {}</text:p>",
                        if done { "☑" } else { "☐" },
                        text.trim_start_matches(['☐', '☑', ' '])
                    ));
                } else {
                    let text = odt_inline(inner, &mut pictures);
                    body.push_str(&format!("<text:p>{text}</text:p>"));
                }
            }
        }
    }
    if last < html.len() {
        let loose = odt_inline(&html[last..], &mut pictures);
        if !loose.is_empty() {
            body.push_str(&format!("<text:p>{loose}</text:p>"));
        }
    }
    if body.is_empty() {
        body.push_str("<text:p/>");
    }

    let (width_mm, height_mm) = setup.dimensions_mm();
    let margin_cm = setup.margin_mm / 10.;
    let label = |template: &str| {
        let mut out = String::new();
        let mut rest = template;
        loop {
            let next = ["{page}", "{pages}", "{title}", "{date}"]
                .iter()
                .filter_map(|mark| rest.find(mark).map(|at| (at, *mark)))
                .min_by_key(|(at, _)| *at);
            let Some((at, mark)) = next else {
                out.push_str(&esc(rest));
                break;
            };
            out.push_str(&esc(&rest[..at]));
            match mark {
                "{page}" => out.push_str("<text:page-number/>"),
                "{pages}" => out.push_str("<text:page-count/>"),
                "{title}" => out.push_str(&esc(title)),
                _ => out.push_str("<text:date/>"),
            }
            rest = &rest[at + mark.len()..];
        }
        out
    };
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2">
<office:styles>
<style:page-layout style:name="BrisaPage"><style:page-layout-properties fo:page-width="{:.2}cm" fo:page-height="{:.2}cm" fo:margin-top="{margin_cm:.2}cm" fo:margin-bottom="{margin_cm:.2}cm" fo:margin-left="{margin_cm:.2}cm" fo:margin-right="{margin_cm:.2}cm" style:print-orientation="{}"/></style:page-layout>
</office:styles>
<office:master-styles>
<style:master-page style:name="Standard" style:page-layout-name="BrisaPage">
<style:header><text:p>{}</text:p></style:header>
<style:footer><text:p>{}</text:p></style:footer>
</style:master-page>
</office:master-styles>
</office:document-styles>"#,
        width_mm / 10.,
        height_mm / 10.,
        if setup.landscape { "landscape" } else { "portrait" },
        label(&setup.header),
        label(&setup.footer)
    );
    let content = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" office:version="1.2">
<office:automatic-styles>
<style:style style:name="BrisaBold" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style>
<style:style style:name="BrisaItalic" style:family="text"><style:text-properties fo:font-style="italic"/></style:style>
<style:style style:name="BrisaStrike" style:family="text"><style:text-properties style:text-line-through-style="solid"/></style:style>
<style:style style:name="BrisaUnderline" style:family="text"><style:text-properties style:text-underline-style="solid"/></style:style>
<style:style style:name="BrisaMark" style:family="text"><style:text-properties fo:background-color="#fff3a3"/></style:style>
<style:style style:name="BrisaCode" style:family="text"><style:text-properties style:font-name="Liberation Mono"/></style:style>
<style:style style:name="BrisaQuote" style:family="paragraph"><style:paragraph-properties fo:margin-left="1cm"/></style:style>
<style:style style:name="BrisaCodeP" style:family="paragraph"><style:text-properties style:font-name="Liberation Mono"/></style:style>
<style:style style:name="BrisaPageBreak" style:family="paragraph"><style:paragraph-properties fo:break-before="page"/></style:style>
<style:style style:name="BrisaTable" style:family="table"><style:table-properties style:width="17cm"/></style:style>
<style:style style:name="BrisaCell" style:family="table-cell"><style:table-cell-properties fo:border="0.5pt solid #a9b7cf" fo:padding="0.15cm"/></style:style>
</office:automatic-styles>
<office:body><office:text>{body}</office:text></office:body>
</office:document-content>"##
    );
    let meta = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/" office:version="1.2"><office:meta><dc:title>{}</dc:title><meta:generator xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0">Brisa</meta:generator></office:meta></office:document-meta>"#,
        esc(title)
    );
    let mut manifest = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2">
<manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/>
<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
<manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/>
<manifest:file-entry manifest:full-path="meta.xml" manifest:media-type="text/xml"/>
"#,
    );
    for (name, _) in &pictures {
        manifest.push_str(&format!(
            r#"<manifest:file-entry manifest:full-path="{}" manifest:media-type="image/{}"/>"#,
            name,
            if name.ends_with(".png") { "png" } else { "jpeg" }
        ));
    }
    manifest.push_str("</manifest:manifest>");

    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    // El mimetype va primero y sin comprimir, como exige ODF.
    zip.start_file(
        "mimetype",
        FileOptions::default().compression_method(CompressionMethod::Stored),
    )?;
    zip.write_all(b"application/vnd.oasis.opendocument.text")?;
    for (name, data) in [
        ("META-INF/manifest.xml", manifest.as_bytes()),
        ("content.xml", content.as_bytes()),
        ("styles.xml", styles.as_bytes()),
        ("meta.xml", meta.as_bytes()),
    ] {
        zip.start_file(
            name,
            FileOptions::default().compression_method(CompressionMethod::Deflated),
        )?;
        zip.write_all(data)?;
    }
    for (name, bytes) in &pictures {
        zip.start_file(
            name,
            FileOptions::default().compression_method(CompressionMethod::Stored),
        )?;
        zip.write_all(bytes)?;
    }
    Ok(zip.finish()?.into_inner())
}

const TEXT_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
const TABLE_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const DRAW_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

fn odt_inline_import(
    node: roxmltree::Node,
    zip: &mut ZipArchive<Cursor<Vec<u8>>>,
    budget: &mut usize,
) -> Result<String> {
    let mut out = String::new();
    for child in node.children() {
        if child.is_text() {
            out.push_str(&esc(child.text().unwrap_or_default()));
            continue;
        }
        if !child.is_element() {
            continue;
        }
        match (child.tag_name().namespace(), child.tag_name().name()) {
            (Some(TEXT_NS), "a") => {
                let href = child.attribute((XLINK_NS, "href")).unwrap_or_default();
                let inner = odt_inline_import(child, zip, budget)?;
                if crate::editor::valid_link(href) {
                    out.push_str(&format!(r#"<a href="{}">{inner}</a>"#, esc_attr(href)));
                } else {
                    out.push_str(&inner);
                }
            }
            (Some(TEXT_NS), "note") => {
                let note = child
                    .descendants()
                    .find(|n| n.has_tag_name((TEXT_NS, "note-body")))
                    .map(|body| {
                        body.descendants()
                            .filter(|n| n.is_text())
                            .filter_map(|n| n.text())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                let citation = child
                    .descendants()
                    .find(|n| n.has_tag_name((TEXT_NS, "note-citation")))
                    .and_then(|n| n.text())
                    .unwrap_or("1");
                out.push_str(&format!(
                    r#"<sup data-footnote="{}">{}</sup>"#,
                    esc_attr(note.trim()),
                    esc(citation)
                ));
            }
            (Some(TEXT_NS), "line-break") => out.push_str("<br>"),
            (Some(TEXT_NS), "tab") => out.push_str("&nbsp;&nbsp;&nbsp;&nbsp;"),
            (Some(TEXT_NS), "s") => out.push(' '),
            (Some(DRAW_NS), "frame") | (Some(DRAW_NS), "image") => {
                if let Some(href) = child
                    .descendants()
                    .find(|n| n.has_tag_name((DRAW_NS, "image")))
                    .and_then(|n| n.attribute((XLINK_NS, "href")))
                    .or_else(|| child.attribute((XLINK_NS, "href")))
                {
                    if href.starts_with("Pictures/") && !href.contains("..") {
                        if let Ok(file) = zip.by_name(href) {
                            ensure!(
                                file.size() <= *budget as u64,
                                "Las imágenes superan el límite"
                            );
                            let mut bytes = Vec::new();
                            file.take(*budget as u64 + 1).read_to_end(&mut bytes)?;
                            *budget = budget
                                .checked_sub(bytes.len())
                                .context("Imágenes demasiado grandes")?;
                            let kind = if href.ends_with(".png") {
                                "png"
                            } else {
                                "jpeg"
                            };
                            out.push_str(&format!(
                                r#"<img width="600" src="data:image/{kind};base64,{}"/>"#,
                                B64.encode(bytes)
                            ));
                        }
                    }
                }
            }
            _ => {
                // span y demás contenedores: se conserva el texto interior.
                out.push_str(&odt_inline_import(child, zip, budget)?);
            }
        }
        ensure!(out.len() <= MAX, "El contenido supera los 16 MB");
    }
    Ok(out)
}

pub fn odt_import(bytes: &[u8]) -> Result<String> {
    ensure!(bytes.len() <= MAX, "El archivo supera los 16 MB");
    let mut zip = ZipArchive::new(Cursor::new(bytes.to_vec()))?;
    let mut content = String::new();
    {
        let file = zip
            .by_name("content.xml")
            .context("No se reconoce el formato ODT")?;
        ensure!(file.size() <= MAX as u64, "Documento demasiado grande");
        file.take((MAX + 1) as u64).read_to_string(&mut content)?;
    }
    ensure!(content.len() <= MAX, "Documento demasiado grande");
    let doc = roxmltree::Document::parse_with_options(
        &content,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 500_000,
            ..Default::default()
        },
    )?;
    let text_root = doc
        .descendants()
        .find(|n| n.has_tag_name(("urn:oasis:names:tc:opendocument:xmlns:office:1.0", "text")))
        .context("Falta el cuerpo del documento")?;
    let mut out = String::new();
    let mut budget = MAX;
    for node in text_root.children().filter(|n| n.is_element()) {
        match (node.tag_name().namespace(), node.tag_name().name()) {
            (Some(TEXT_NS), "h") => {
                let level = node
                    .attribute((TEXT_NS, "outline-level"))
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 6);
                out.push_str(&format!(
                    "<h{level}>{}</h{level}>",
                    odt_inline_import(node, &mut zip, &mut budget)?
                ));
            }
            (Some(TEXT_NS), "p") => {
                let inner = odt_inline_import(node, &mut zip, &mut budget)?;
                if inner.trim_start().starts_with('☑') || inner.trim_start().starts_with('☐') {
                    let done = inner.trim_start().starts_with('☑');
                    out.push_str(&format!(
                        "<p data-task=\"{}\">{}</p>",
                        u8::from(done),
                        inner.trim_start()
                    ));
                } else {
                    out.push_str(&format!("<p>{inner}</p>"));
                }
            }
            (Some(TEXT_NS), "list") => {
                for item in node
                    .descendants()
                    .filter(|n| n.has_tag_name((TEXT_NS, "list-item")))
                {
                    if let Some(p) = item
                        .children()
                        .find(|n| n.has_tag_name((TEXT_NS, "p")))
                    {
                        out.push_str(&format!(
                            "<p>• {}</p>",
                            odt_inline_import(p, &mut zip, &mut budget)?
                        ));
                    }
                }
            }
            (Some(TABLE_NS), "table") => {
                out.push_str("<table>");
                for row in node
                    .children()
                    .filter(|n| n.has_tag_name((TABLE_NS, "table-row")))
                {
                    out.push_str("<tr>");
                    for cell in row.children().filter(|n| {
                        n.has_tag_name((TABLE_NS, "table-cell"))
                            || n.has_tag_name((TABLE_NS, "covered-table-cell"))
                    }) {
                        if cell.has_tag_name((TABLE_NS, "covered-table-cell")) {
                            continue;
                        }
                        let colspan = cell
                            .attribute((TABLE_NS, "number-columns-spanned"))
                            .unwrap_or("1");
                        let rowspan = cell
                            .attribute((TABLE_NS, "number-rows-spanned"))
                            .unwrap_or("1");
                        let inner = cell
                            .children()
                            .filter(|n| n.has_tag_name((TEXT_NS, "p")))
                            .map(|p| odt_inline_import(p, &mut zip, &mut budget))
                            .collect::<Result<Vec<_>>>()?
                            .join("<br>");
                        out.push_str(&format!(
                            r#"<td colspan="{colspan}" rowspan="{rowspan}">{}</td>"#,
                            strip_tags(&inner)
                        ));
                    }
                    out.push_str("</tr>");
                }
                out.push_str("</table>");
            }
            _ => {}
        }
        ensure!(out.len() <= MAX, "El contenido supera los 16 MB");
    }
    if out.is_empty() {
        out.push_str("<p></p>");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_ida_y_vuelta() {
        let html = "<h1>Título</h1><p>Hola <strong>mundo</strong> y <a href=\"https://example.com\">enlace</a><sup data-footnote=\"Una nota\">1</sup></p><p data-task=\"1\">☑ Hecho</p><table><tr><td>A</td><td>B</td></tr><tr><td>1</td><td>2</td></tr></table>";
        let md = markdown_export(html, "Título");
        assert!(md.contains("# Título"), "{md}");
        assert!(md.contains("**mundo**"), "{md}");
        assert!(md.contains("[enlace](https://example.com)"), "{md}");
        assert!(md.contains("[^1]: Una nota"), "{md}");
        assert!(md.contains("- [x] Hecho"), "{md}");
        assert!(md.contains("| A | B |"), "{md}");
        let back = markdown_import(&md);
        assert!(back.contains("<h1>Título</h1>"), "{back}");
        assert!(back.contains("<strong>mundo</strong>"), "{back}");
        assert!(back.contains("data-footnote=\"Una nota\""), "{back}");
        assert!(back.contains("data-task=\"1\""), "{back}");
        assert!(back.contains("<table>"), "{back}");
    }

    #[test]
    fn odt_ida_y_vuelta() -> Result<()> {
        let setup = crate::canvas::PageSetup {
            size: "A5".into(),
            landscape: true,
            header: "Cabecera {title}".into(),
            footer: "Página {page} de {pages}".into(),
            ..Default::default()
        };
        let html = format!(
            "<!--brisa-page:{}--><h1>Título</h1><p>Hola <em>català</em></p><table><tr><td colspan=\"2\">Ancha</td></tr><tr><td>A</td><td>B</td></tr></table>",
            B64.encode(setup.to_json_public().to_string())
        );
        let bytes = odt_export(&html, "Título")?;
        let mut zip = ZipArchive::new(Cursor::new(bytes.clone()))?;
        let mut mimetype = String::new();
        zip.by_name("mimetype")?.read_to_string(&mut mimetype)?;
        assert_eq!(mimetype, "application/vnd.oasis.opendocument.text");
        let mut styles = String::new();
        zip.by_name("styles.xml")?.read_to_string(&mut styles)?;
        assert!(styles.contains("page-width=\"21.00cm\""), "{styles}");
        assert!(styles.contains("<text:page-number/>"), "{styles}");
        let back = odt_import(&bytes)?;
        assert!(back.contains("<h1>Título</h1>"), "{back}");
        assert!(back.contains("català"), "{back}");
        assert!(back.contains("colspan=\"2\""), "{back}");
        Ok(())
    }
}
