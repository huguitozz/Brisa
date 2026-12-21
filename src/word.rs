//! Conversión básica de DOCX, sin ejecutar macros ni cargar recursos externos.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use regex::Regex;
use serde_json::{Value, json};
use std::io::{Cursor, Read, Write};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::FileOptions};

const MAX: usize = 10 * 1024 * 1024;
const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const TYPES: &str = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
const RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;

fn escape(s: &str) -> String {
    html_escape::encode_text(s).into_owned()
}

#[derive(Default, Clone)]
struct Style {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    ignore: bool,
    color: String,
    size: u16,
    level: Option<u8>,
    align: String,
}
fn block(tag: &str) -> bool {
    matches!(
        tag,
        "div"
            | "p"
            | "section"
            | "blockquote"
            | "li"
            | "td"
            | "tr"
            | "pre"
            | "address"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
    )
}
fn valid_color(s: &str) -> bool {
    s.len() == 6 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

impl Style {
    fn attr(&mut self, key: &str, val: &str) {
        match key {
            "align" | "text-align" if matches!(val, "left" | "right" | "center" | "justify") => {
                self.align = if val == "justify" { "both" } else { val }.into()
            }
            "font-weight" if matches!(val, "bold" | "600" | "700" | "800" | "900") => {
                self.bold = true
            }
            "font-style" if val == "italic" => self.italic = true,
            "text-decoration" if val.contains("underline") => self.underline = true,
            "color" if val.starts_with('#') && valid_color(&val[1..]) => {
                self.color = val[1..].into()
            }
            "color" if val.starts_with("rgb(") && val.ends_with(')') => {
                let rgb: Vec<_> = val[4..val.len() - 1]
                    .split(',')
                    .take(4)
                    .filter_map(|s| s.trim().parse::<u8>().ok())
                    .collect();
                if rgb.len() == 3 {
                    self.color = format!("{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
                }
            }
            "size" => {
                if let Ok(n @ 1..=7) = val.parse::<usize>() {
                    self.size = [15, 20, 24, 27, 36, 48, 72][n - 1]
                }
            }
            "font-size" => {
                for (unit, factor) in [("pt", 2.), ("px", 1.5)] {
                    if let Some(n) = val
                        .strip_suffix(unit)
                        .and_then(|n| n.trim().parse::<f32>().ok())
                    {
                        self.size = (n * factor).round().clamp(2., 400.) as u16;
                    }
                }
            }
            _ => (),
        }
    }
    fn paragraph(&self, out: &mut String, open: &mut bool) {
        if *open {
            return;
        }
        *open = true;
        out.push_str("<w:p><w:pPr>");
        if !self.align.is_empty() {
            out.push_str(&format!(r#"<w:jc w:val="{}"/>"#, self.align))
        }
        if let Some(n) = self.level {
            out.push_str(&format!(r#"<w:outlineLvl w:val="{n}"/>"#))
        }
        out.push_str("</w:pPr>");
    }
    fn text(&self, out: &mut String, open: &mut bool, s: &str) {
        if self.ignore || (!*open && s.trim().is_empty()) {
            return;
        }
        self.paragraph(out, open);
        out.push_str("<w:r><w:rPr>");
        for (enabled, key) in [
            (self.bold, "b"),
            (self.italic, "i"),
            (self.strike, "strike"),
        ] {
            if enabled {
                out.push_str(&format!("<w:{key}/>"))
            }
        }
        if !self.color.is_empty() {
            out.push_str(&format!(r#"<w:color w:val="{}"/>"#, self.color))
        }
        if self.size != 0 {
            out.push_str(&format!(r#"<w:sz w:val="{}"/>"#, self.size))
        }
        if self.underline {
            out.push_str(r#"<w:u w:val="single"/>"#)
        }
        out.push_str(r#"</w:rPr><w:t xml:space="preserve">"#);
        let mut decoded = html_escape::decode_html_entities(s).into_owned();
        decoded.retain(|c| {
            matches!(c, '\n' | '\r' | '\t') || (c >= ' ' && c != '\u{ffff}' && c != '\u{fffe}')
        });
        out.push_str(&escape(&decoded));
        out.push_str("</w:t></w:r>");
    }
}

fn finish(out: &mut String, open: &mut bool) {
    if *open {
        out.push_str("</w:p>");
        *open = false
    }
}

fn pack(source: &str) -> Result<String> {
    ensure!(source.len() <= MAX, "El HTML supera los 10 MiB.");
    let token = Regex::new(r#"(?s)<(?:[^<>"']|"[^"]*"|'[^']*')*>|[^<]+|<"#)?;
    let attrs = Regex::new(r#"([a-z-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#)?;
    let mut p = Style::default();
    let mut stack: Vec<(String, Style)> = vec![];
    let mut lists: Vec<Option<usize>> = vec![];
    let mut open = false;
    let mut out = format!(r#"<w:document xmlns:w="{WORD}"><w:body>"#);
    for m in token.find_iter(source) {
        ensure!(out.len() <= MAX, "El documento supera los 10 MiB.");
        let s = m.as_str();
        if !s.starts_with('<') || s == "<" {
            p.text(&mut out, &mut open, s);
            continue;
        }
        let raw = s[1..s.len() - 1]
            .trim()
            .trim_end_matches('/')
            .to_ascii_lowercase();
        let tag = raw
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");
        if tag.is_empty() || tag.starts_with('!') {
            continue;
        }
        if raw.starts_with('/') {
            if let Some(pos) = stack.iter().rposition(|(name, _)| name == tag) {
                while stack.len() > pos {
                    let (name, old) = stack.pop().unwrap();
                    if !p.ignore {
                        if name == "p" {
                            p.paragraph(&mut out, &mut open)
                        }
                        if block(&name) {
                            finish(&mut out, &mut open)
                        }
                        if matches!(name.as_str(), "ol" | "ul") {
                            lists.pop();
                        }
                    }
                    p = old;
                }
            }
            continue;
        }
        if tag == "br" {
            if !p.ignore {
                p.paragraph(&mut out, &mut open);
                out.push_str("<w:r><w:br/></w:r>")
            }
            continue;
        }
        if matches!(
            tag,
            "img"
                | "input"
                | "meta"
                | "link"
                | "hr"
                | "source"
                | "col"
                | "base"
                | "area"
                | "embed"
                | "param"
                | "track"
                | "wbr"
        ) {
            continue;
        }
        ensure!(stack.len() < 128, "El HTML tiene demasiados niveles.");
        stack.push((tag.to_string(), p.clone()));
        if matches!(tag, "style" | "script" | "head" | "template") {
            p.ignore = true
        }
        if p.ignore {
            continue;
        }
        if block(tag) {
            finish(&mut out, &mut open)
        }
        match tag {
            "b" | "strong" => p.bold = true,
            "i" | "em" => p.italic = true,
            "u" => p.underline = true,
            "s" | "del" | "strike" => p.strike = true,
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let n = tag.as_bytes()[1] - b'1';
                p.level = Some(n);
                p.bold = true;
                p.size = [44, 36, 30, 26, 24, 22][n as usize];
            }
            "ol" => lists.push(Some(0)),
            "ul" => lists.push(None),
            "li" => {
                if let Some(list) = lists.last_mut() {
                    if let Some(n) = list {
                        *n += 1;
                        p.text(&mut out, &mut open, &format!("{}. ", *n))
                    } else {
                        p.text(&mut out, &mut open, "• ")
                    }
                }
            }
            _ => (),
        }
        for a in attrs.captures_iter(&raw) {
            let v = (2..=4).find_map(|i| a.get(i)).unwrap().as_str();
            if &a[1] == "style" {
                for pair in v.split(';') {
                    if let Some((key, val)) = pair.split_once(':') {
                        p.attr(key.trim(), val.trim())
                    }
                }
            } else {
                p.attr(&a[1], v)
            }
        }
    }
    finish(&mut out, &mut open);
    if out.ends_with("<w:body>") {
        out.push_str("<w:p/>")
    }
    out.push_str("</w:body></w:document>");
    ensure!(out.len() <= MAX, "El documento supera los 10 MiB.");
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in [
        ("[Content_Types].xml", TYPES),
        ("_rels/.rels", RELS),
        ("word/document.xml", out.as_str()),
    ] {
        zip.start_file(
            name,
            FileOptions::default().compression_method(CompressionMethod::Deflated),
        )?;
        zip.write_all(data.as_bytes())?;
    }
    Ok(B64.encode(zip.finish()?.into_inner()))
}

fn prop<'a, 'b>(node: roxmltree::Node<'a, 'b>, key: &str) -> &'a str {
    node.children()
        .find(|c| c.has_tag_name((WORD, key)))
        .map(|c| c.attribute((WORD, "val")).unwrap_or("1"))
        .unwrap_or("")
}
fn unpack(data: &str) -> Result<String> {
    ensure!(
        data.len() <= 4 * ((MAX + 2) / 3),
        "El archivo supera los 10 MiB."
    );
    let raw = B64.decode(data)?;
    ensure!(raw.len() <= MAX, "El archivo supera los 10 MiB.");
    let mut zip = ZipArchive::new(Cursor::new(raw))?;
    let file = zip.by_name("word/document.xml")?;
    ensure!(file.size() <= MAX as u64, "Documento demasiado grande.");
    let mut xml = String::new();
    file.take((MAX + 1) as u64).read_to_string(&mut xml)?;
    ensure!(xml.len() <= MAX, "Documento demasiado grande.");
    let doc = roxmltree::Document::parse_with_options(
        &xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 500_000,
            ..Default::default()
        },
    )?;
    ensure!(
        doc.root_element().has_tag_name((WORD, "document")),
        "No se reconoce el formato de Word."
    );
    let mut out = String::new();
    for para in doc.descendants().filter(|n| n.has_tag_name((WORD, "p"))) {
        let mut tag = "p".to_string();
        let mut attr = String::new();
        if let Some(pp) = para.children().find(|n| n.has_tag_name((WORD, "pPr"))) {
            let style = prop(pp, "pStyle").to_ascii_lowercase();
            if let Some(n @ 1..=6) = style
                .strip_prefix("heading")
                .and_then(|n| n.trim().parse::<u8>().ok())
            {
                tag = format!("h{n}")
            } else if let Ok(n @ 0..=5) = prop(pp, "outlineLvl").parse::<u8>() {
                tag = format!("h{}", n + 1)
            }
            let align = prop(pp, "jc");
            if matches!(align, "left" | "right" | "center" | "both") {
                attr = format!(
                    r#" style="text-align:{}""#,
                    if align == "both" { "justify" } else { align }
                )
            }
        }
        out.push_str(&format!("<{tag}{attr}>"));
        let start = out.len();
        for run in para.descendants().filter(|n| n.has_tag_name((WORD, "r"))) {
            let mut s = String::new();
            for node in run
                .children()
                .filter(|n| n.tag_name().namespace() == Some(WORD))
            {
                match node.tag_name().name() {
                    "t" => s.push_str(&escape(node.text().unwrap_or(""))),
                    "br" | "cr" => s.push_str("<br>"),
                    "tab" => s.push_str("&nbsp;&nbsp;&nbsp;&nbsp;"),
                    _ => (),
                }
            }
            if let Some(rp) = run.children().find(|n| n.has_tag_name((WORD, "rPr"))) {
                for (key, t) in [("b", "strong"), ("i", "em"), ("u", "u"), ("strike", "s")] {
                    if !matches!(prop(rp, key), "" | "0" | "false" | "off" | "none") {
                        s = format!("<{t}>{s}</{t}>")
                    }
                }
                let mut style = String::new();
                let color = prop(rp, "color");
                if valid_color(color) {
                    style.push_str(&format!("color:#{color};"))
                }
                if let Ok(n @ 2..=400) = prop(rp, "sz").parse::<u16>() {
                    style.push_str(&format!("font-size:{}pt;", n as f32 / 2.))
                }
                if !style.is_empty() {
                    s = format!(r#"<span style="{style}">{s}</span>"#)
                }
            }
            out.push_str(&s);
            ensure!(out.len() <= MAX, "El contenido supera los 10 MiB.");
        }
        if out.len() == start {
            out.push_str("<br>")
        }
        out.push_str(&format!("</{tag}>"));
        ensure!(out.len() <= MAX, "El contenido supera los 10 MiB.");
    }
    Ok(out)
}

pub fn convert(body: &Value) -> Result<Value> {
    match (body.get("html"), body.get("data")) {
        (Some(Value::String(s)), None) => Ok(json!({"data":pack(s)?})),
        (None, Some(Value::String(s))) => Ok(
            json!({"html":unpack(s).context("DOCX no válido, protegido o demasiado grande (máximo 10 MiB).")?}),
        ),
        _ => bail!("Se requiere HTML o un DOCX."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip() -> Result<()> {
        let packed = convert(
            &json!({"html":"<h1>Título</h1><p style='text-align:center'><b>Hola</b> &amp; <em>català</em><br>🎮</p><ul><li>Uno</li></ul><script>oculto</script>"}),
        )?;
        let unpacked = convert(&packed)?;
        let text = unpacked["html"].as_str().unwrap();
        for s in [
            "<h1>",
            "Título",
            "text-align:center",
            "<strong>Hola</strong>",
            "&amp;",
            "<em>català</em>",
            "<br>🎮",
            "• Uno",
        ] {
            assert!(text.contains(s), "{text}")
        }
        assert!(!text.contains("oculto"));
        Ok(())
    }
    #[test]
    fn invalid() {
        for value in [
            json!({"data":"aaaa"}),
            json!({"html":"","data":""}),
            json!({}),
            json!({"html":"<p>".repeat(129)}),
        ] {
            assert!(convert(&value).is_err())
        }
    }
}
