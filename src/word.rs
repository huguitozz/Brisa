//! Conversión básica de DOCX, sin ejecutar macros ni cargar recursos externos.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use regex::Regex;
use serde_json::{Value, json};
use std::io::{Cursor, Read, Write};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::FileOptions};

const MAX: usize = 10 * 1024 * 1024;
const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const TYPES: &str = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="jpeg" ContentType="image/jpeg"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
const RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;

const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";

fn font_name(css: &str) -> &'static str {
    crate::fonts::canonical(css)
}

fn dimensions(bytes: &[u8]) -> Option<(&'static str, u32, u32)> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let kind = match reader.format()? {
        image::ImageFormat::Png => "png",
        image::ImageFormat::Jpeg => "jpeg",
        _ => return None,
    };
    let (w, h) = reader.into_dimensions().ok()?;
    (w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 40_000_000).then_some((kind, w, h))
}

struct Picture {
    filename: String,
    bytes: Vec<u8>,
}
fn add_picture(
    pictures: &mut Vec<Picture>,
    attrs: &Regex,
    html: &str,
    out: &mut String,
    rel_id: usize,
) -> Result<String> {
    let mut width = None;
    let mut src = "";
    let mut caption = String::new();
    let mut crop = [0f32; 4];
    for a in attrs.captures_iter(html) {
        let v = (2..=4).find_map(|i| a.get(i)).unwrap().as_str();
        match &a[1] {
            "width" => width = v.parse::<u32>().ok(),
            "src" => src = v,
            "data-caption" => {
                caption = html_escape::decode_html_entities(v).into_owned()
            }
            "data-crop" => {
                for (slot, part) in crop.iter_mut().zip(v.split(',')) {
                    *slot = part.parse::<f32>().unwrap_or(0.).clamp(0., 45.);
                }
            }
            _ => (),
        }
    }
    let Some(encoded) = src
        .strip_prefix("data:image/png;base64,")
        .or_else(|| src.strip_prefix("data:image/jpeg;base64,"))
    else {
        return Ok(String::new());
    };
    let bytes = B64.decode(encoded).context("Imagen dañada.")?;
    let (ext, w, h) = dimensions(&bytes).context("Imagen no compatible o demasiado grande.")?;
    let (bytes, ext, w, h) = if crop.iter().any(|value| *value > 0.) {
        let image = image::load_from_memory(&bytes)?;
        let x = (w as f32 * crop[0] / 100.) as u32;
        let y = (h as f32 * crop[1] / 100.) as u32;
        let crop_w = ((w as f32 * (100. - crop[0] - crop[2]) / 100.) as u32).max(1);
        let crop_h = ((h as f32 * (100. - crop[1] - crop[3]) / 100.) as u32).max(1);
        let cropped = image.crop_imm(x, y, crop_w.min(w - x), crop_h.min(h - y));
        let mut encoded = Cursor::new(Vec::new());
        let format = if ext == "png" {
            image::ImageFormat::Png
        } else {
            image::ImageFormat::Jpeg
        };
        cropped.write_to(&mut encoded, format)?;
        (encoded.into_inner(), ext, cropped.width(), cropped.height())
    } else {
        (bytes, ext, w, h)
    };
    let id = pictures.len() + 1;
    ensure!(id <= 512, "Demasiadas imágenes en el documento.");
    let filename = format!("media/image{id}.{ext}");
    pictures.push(Picture { filename, bytes });
    // 1 px a 96 ppp equivale a 9525 EMU. Ajustar al área imprimible sin deformar.
    let scale = (width.unwrap_or(w).clamp(1, 600) as f64 / w as f64).min(840.0 / h as f64);
    let cx = (scale * w as f64 * 9525.).round().max(1.) as u64;
    let cy = (scale * h as f64 * 9525.).round().max(1.) as u64;
    out.push_str(&format!(r#"<w:r><w:drawing><wp:inline><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{id}" name="Imagen {id}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="Imagen {id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId{rel_id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#));
    Ok(caption)
}

fn checkbox(out: &mut String, on: bool, id: u32) {
    let value = u8::from(on);
    let mark = if on { "☑" } else { "☐" };
    out.push_str(&format!(r#"<w:sdt><w:sdtPr><w:id w:val="{id}"/><w14:checkbox><w14:checked w14:val="{value}"/><w14:checkedState w14:val="2611" w14:font="Segoe UI Symbol"/><w14:uncheckedState w14:val="2610" w14:font="Segoe UI Symbol"/></w14:checkbox></w:sdtPr><w:sdtContent><w:r><w:t>{mark}</w:t></w:r></w:sdtContent></w:sdt>"#));
}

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
    font: &'static str,
    vertical: &'static str,
    line: u16,
    highlight: bool,
    link_rel: String,
    link_anchor: String,
    footnote: usize,
    change: u8,
}
fn block(tag: &str) -> bool {
    matches!(
        tag,
        "div"
            | "p"
            | "section"
            | "blockquote"
            | "li"
            | "table"
            | "th"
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
            "font-family" => self.font = font_name(val),
            "line-height" => {
                if let Ok(n) = val.parse::<f32>() {
                    self.line = (n.clamp(0.7, 4.0) * 240.).round() as u16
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
        if self.line > 0 {
            out.push_str(&format!(
                r#"<w:spacing w:line="{}" w:lineRule="auto"/>"#,
                self.line
            ));
        }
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
        if !self.link_rel.is_empty() {
            out.push_str(&format!(r#"<w:hyperlink r:id="{}">"#, self.link_rel));
        } else if !self.link_anchor.is_empty() {
            out.push_str(&format!(
                r#"<w:hyperlink w:anchor="{}">"#,
                html_escape::encode_double_quoted_attribute(&self.link_anchor)
            ));
        }
        match self.change {
            1 => out.push_str(r#"<w:ins w:id="1" w:author="Brisa" w:date="2026-01-01T00:00:00Z">"#),
            2 => out.push_str(r#"<w:del w:id="2" w:author="Brisa" w:date="2026-01-01T00:00:00Z">"#),
            _ => {}
        }
        out.push_str("<w:r><w:rPr>");
        if !self.font.is_empty() {
            out.push_str(&format!(
                r#"<w:rFonts w:ascii="{0}" w:hAnsi="{0}"/>"#,
                self.font
            ));
        }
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
        if self.highlight {
            out.push_str(r#"<w:highlight w:val="yellow"/>"#);
        }
        if !self.vertical.is_empty() {
            out.push_str(&format!(r#"<w:vertAlign w:val="{}"/>"#, self.vertical));
        }
        if self.underline {
            out.push_str(r#"<w:u w:val="single"/>"#)
        }
        out.push_str("</w:rPr>");
        let mut decoded = html_escape::decode_html_entities(s).into_owned();
        decoded.retain(|c| {
            matches!(c, '\n' | '\r' | '\t') || (c >= ' ' && c != '\u{ffff}' && c != '\u{fffe}')
        });
        if self.change == 2 {
            out.push_str(r#"<w:delText xml:space="preserve">"#);
            out.push_str(&escape(&decoded));
            out.push_str("</w:delText>");
        } else {
            out.push_str(r#"<w:t xml:space="preserve">"#);
            out.push_str(&escape(&decoded));
            out.push_str("</w:t>");
        }
        if self.footnote != 0 {
            out.push_str(&format!(
                r#"<w:footnoteReference w:id="{}"/>"#,
                self.footnote
            ));
        }
        out.push_str("</w:r>");
        match self.change {
            1 => out.push_str("</w:ins>"),
            2 => out.push_str("</w:del>"),
            _ => {}
        }
        if !self.link_rel.is_empty() || !self.link_anchor.is_empty() {
            out.push_str("</w:hyperlink>");
        }
    }
}

fn finish(out: &mut String, open: &mut bool) {
    if *open {
        out.push_str("</w:p>");
        *open = false
    }
}

fn parse_meta(source: &str) -> serde_json::Value {
    for marker in ["<!--brisa-meta:", "<!--brisa-page:"] {
        if let Some(rest) = source.split(marker).nth(1) {
            if let Some((encoded, _)) = rest.split_once("-->") {
                if let Ok(bytes) = B64.decode(encoded.trim()) {
                    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                        return if marker.contains("page") {
                            serde_json::json!({"setup":value})
                        } else {
                            value
                        };
                    }
                }
            }
        }
    }
    serde_json::json!({})
}

fn sect_pr(setup: &crate::canvas::PageSetup, header_rel: &str, footer_rel: &str) -> String {
    let (width_mm, height_mm) = setup.dimensions_mm();
    let twips = |mm: f32| (mm * 1440. / 25.4).round() as i64;
    let margin = twips(setup.margin_mm);
    let format = match setup.number_format.as_str() {
        "roman" => "lowerRoman",
        "alpha" => "lowerLetter",
        _ => "decimal",
    };
    format!(
        r#"<w:sectPr><w:headerReference w:type="default" r:id="{header_rel}"/><w:footerReference w:type="default" r:id="{footer_rel}"/><w:pgSz w:w="{}" w:h="{}" w:orient="{}"/><w:pgMar w:top="{margin}" w:right="{margin}" w:bottom="{margin}" w:left="{margin}" w:header="720" w:footer="720"/><w:pgNumType w:start="{}" w:fmt="{format}"/></w:sectPr>"#,
        twips(width_mm),
        twips(height_mm),
        if setup.landscape { "landscape" } else { "portrait" },
        setup.number_start
    )
}

fn header_footer_xml(root: &str, template: &str, is_footer: bool) -> String {
    let mut out = format!(
        r#"<w:{root} xmlns:w="{WORD}" xmlns:r="{REL_NS}"><w:p><w:pPr><w:jc w:val="center"/></w:pPr>"#
    );
    let mut rest = template;
    loop {
        let next = ["{page}", "{pages}", "{title}", "{date}"]
            .iter()
            .filter_map(|mark| rest.find(mark).map(|at| (at, *mark)))
            .min_by_key(|(at, _)| *at);
        let Some((at, mark)) = next else {
            if !rest.is_empty() {
                out.push_str(&format!(
                    r#"<w:r><w:t xml:space="preserve">{}</w:t></w:r>"#,
                    escape(rest)
                ));
            }
            break;
        };
        if at > 0 {
            out.push_str(&format!(
                r#"<w:r><w:t xml:space="preserve">{}</w:t></w:r>"#,
                escape(&rest[..at])
            ));
        }
        match mark {
            "{page}" | "{pages}" => {
                let field = if mark == "{page}" { "PAGE" } else { "NUMPAGES" };
                out.push_str(&format!(
                    r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> {field} </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#
                ));
            }
            "{date}" => {
                out.push_str(&format!(
                    r#"<w:r><w:t>{}</w:t></w:r>"#,
                    chrono::Local::now().format("%d/%m/%Y")
                ));
            }
            _ => {}
        }
        rest = &rest[at + mark.len()..];
    }
    let _ = is_footer;
    out.push_str(&format!("</w:p></w:{root}>"));
    out
}

fn pack(source: &str) -> Result<String> {
    ensure!(source.len() <= MAX, "El HTML supera los 10 MiB.");
    let token = Regex::new(r#"(?s)<(?:[^<>"']|"[^"]*"|'[^']*')*>|[^<]+|<"#)?;
    let attrs = Regex::new(r#"([A-Za-z-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#)?;
    let meta = parse_meta(source);
    let mut setup = crate::canvas::PageSetup::from_json_public(&meta["setup"]);
    let mut p = Style::default();
    // Pila: etiqueta, estilo previo, marcador/comentario abierto si lo hay.
    let mut stack: Vec<(String, Style, Option<(String, usize)>)> = vec![];
    let mut lists: Vec<Option<usize>> = vec![];
    let mut open = false;
    let mut pictures: Vec<(usize, Picture)> = Vec::new();
    let mut relationships: Vec<(usize, String, String, bool)> = Vec::new();
    let mut next_rel = 1usize;
    let header_rel = next_rel;
    next_rel += 1;
    relationships.push((
        header_rel,
        format!("{REL_NS}/header"),
        "header1.xml".into(),
        false,
    ));
    let footer_rel = next_rel;
    next_rel += 1;
    relationships.push((
        footer_rel,
        format!("{REL_NS}/footer"),
        "footer1.xml".into(),
        false,
    ));
    let mut footnotes: Vec<String> = Vec::new();
    let mut table: Option<(usize, usize, Vec<usize>)> = None; // posición, columna, rowspan pendiente
    let mut task_id = 0;
    let mut bookmark_id = 0usize;
    let headings: Vec<(usize, String)> = Regex::new(r"(?s)<h([1-6])[^>]*>(.*?)</h[1-6]>")?
        .captures_iter(source)
        .map(|capture| {
            let text = Regex::new(r"<[^>]*>")
                .unwrap()
                .replace_all(&capture[2], "");
            (
                capture[1].parse::<usize>().unwrap_or(1),
                html_escape::decode_html_entities(&text).trim().to_owned(),
            )
        })
        .filter(|(_, title)| !title.is_empty())
        .collect();
    let mut out = format!(
        r#"<w:document xmlns:w="{WORD}" xmlns:r="{REL_NS}" xmlns:a="{DRAWING}" xmlns:wp="{WP}" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:w14="{W14}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="w14"><w:body>"#
    );
    for m in token.find_iter(source) {
        ensure!(out.len() <= MAX, "El documento supera los 10 MiB.");
        let s = m.as_str();
        if !s.starts_with('<') || s == "<" {
            let mut text = s;
            if !open && !p.ignore && (s.starts_with('☐') || s.starts_with('☑')) {
                p.paragraph(&mut out, &mut open);
                task_id += 1;
                checkbox(&mut out, s.starts_with('☑'), task_id);
                text = &s['☐'.len_utf8()..];
            }
            if !text.is_empty() {
                p.text(&mut out, &mut open, text);
            }
            continue;
        }
        let raw = s[1..s.len() - 1].trim().trim_end_matches('/');
        let tag_owned = raw
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let tag = tag_owned.as_str();
        let attr = |name: &str| {
            attrs.captures_iter(raw).find_map(|capture| {
                capture[1].eq_ignore_ascii_case(name).then(|| {
                    html_escape::decode_html_entities(
                        (2..=4).find_map(|i| capture.get(i)).unwrap().as_str(),
                    )
                    .into_owned()
                })
            })
        };
        if tag.is_empty() || tag.starts_with('!') {
            continue;
        }
        if raw.starts_with('/') {
            if let Some(pos) = stack.iter().rposition(|(name, _, _)| name == tag) {
                while stack.len() > pos {
                    let (name, old, marker) = stack.pop().unwrap();
                    if !p.ignore {
                        if let Some((kind, id)) = &marker {
                            if open {
                                if kind == "bookmark" {
                                    out.push_str(&format!(
                                        r#"<w:bookmarkEnd w:id="{id}"/>"#
                                    ));
                                } else if kind == "comment" {
                                    out.push_str(&format!(
                                        r#"<w:commentRangeEnd w:id="{id}"/><w:r><w:commentReference w:id="{id}"/></w:r>"#
                                    ));
                                }
                            }
                        }
                        if name == "p" {
                            p.paragraph(&mut out, &mut open)
                        }
                        if block(&name) {
                            finish(&mut out, &mut open)
                        }
                        match name.as_str() {
                            "td" | "th" if table.is_some() => {
                                if !out.ends_with("</w:p>") {
                                    out.push_str("<w:p/>");
                                }
                                out.push_str("</w:tc>");
                            }
                            "tr" if table.is_some() => {
                                if let Some((_, col, pending)) = &mut table {
                                    while *col < pending.len() {
                                        if pending[*col] > 0 {
                                            out.push_str(
                                                "<w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>",
                                            );
                                        }
                                        *col += 1;
                                    }
                                    for slot in pending.iter_mut() {
                                        *slot = slot.saturating_sub(1);
                                    }
                                }
                                out.push_str("</w:tr>");
                            }
                            "table" => {
                                if let Some((pos, _, _)) = table.take() {
                                    let count = out[pos..]
                                        .split("</w:tr>")
                                        .next()
                                        .unwrap_or("")
                                        .matches("<w:tc>")
                                        .count()
                                        .clamp(1, 63);
                                    let grid = format!(r#"<w:gridCol w:w="{}"/>"#, 9000 / count)
                                        .repeat(count);
                                    out.insert_str(pos, &format!("<w:tblGrid>{grid}</w:tblGrid>"));
                                    out.push_str("</w:tbl>");
                                }
                            }
                            _ => (),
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
        if tag == "img" && !p.ignore {
            p.paragraph(&mut out, &mut open);
            let rel = next_rel;
            next_rel += 1;
            let before = pictures.len();
            let mut raw_pictures = Vec::new();
            let caption = add_picture(&mut raw_pictures, &attrs, s, &mut out, rel)?;
            if pictures.len() == before && !raw_pictures.is_empty() {
                let picture = raw_pictures.remove(0);
                relationships.push((
                    rel,
                    format!("{REL_NS}/image"),
                    picture.filename.clone(),
                    false,
                ));
                pictures.push((rel, picture));
            }
            if !caption.is_empty() {
                finish(&mut out, &mut open);
                let mut caption_style = Style::default();
                caption_style.align = "center".into();
                caption_style.size = 20;
                caption_style.color = "5a6a86".into();
                caption_style.text(&mut out, &mut open, &caption);
                finish(&mut out, &mut open);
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
        if tag == "hr" && attr("data-brisa-section").is_some() {
            if !p.ignore {
                finish(&mut out, &mut open);
                out.push_str("<w:p><w:pPr>");
                out.push_str(&sect_pr(
                    &setup,
                    &format!("rId{header_rel}"),
                    &format!("rId{footer_rel}"),
                ));
                out.push_str("</w:pPr></w:p>");
                if let Some(encoded) = attr("data-brisa-section") {
                    if let Ok(bytes) = B64.decode(encoded) {
                        if let Ok(value) =
                            serde_json::from_slice::<serde_json::Value>(&bytes)
                        {
                            setup = crate::canvas::PageSetup::from_json_public(&value);
                        }
                    }
                }
            }
            continue;
        }
        if tag == "nav" && attr("data-brisa-toc").is_some() {
            if !p.ignore {
                finish(&mut out, &mut open);
                let mut title = Style::default();
                title.bold = true;
                title.size = 32;
                title.text(&mut out, &mut open, "Índice");
                finish(&mut out, &mut open);
                // Campo TOC actualizable + entradas estáticas para lectores
                // que no actualizan campos al abrir.
                out.push_str(r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \h \z \u </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r></w:p>"#);
                for (level, heading) in &headings {
                    let slug: String = heading
                        .chars()
                        .flat_map(char::to_lowercase)
                        .map(|c| match c {
                        'á' | 'à' | 'ä' | 'â' => 'a',
                        'é' | 'è' | 'ë' | 'ê' => 'e',
                        'í' | 'ì' | 'ï' | 'î' => 'i',
                        'ó' | 'ò' | 'ö' | 'ô' => 'o',
                        'ú' | 'ù' | 'ü' | 'û' => 'u',
                        'ñ' => 'n',
                        'ç' => 'c',
                        c if c.is_ascii_alphanumeric() => c,
                        _ => '-',
                    })
                        .collect::<String>()
                        .split('-')
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join("-");
                    let mut entry = Style::default();
                    entry.link_anchor = slug;
                    entry.underline = true;
                    entry.color = "245ce5".into();
                    entry.text(
                        &mut out,
                        &mut open,
                        &format!("{}{}", "    ".repeat(level.saturating_sub(1)), heading),
                    );
                    finish(&mut out, &mut open);
                }
                out.push_str(r#"<w:p><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#);
            }
            continue;
        }
        if tag == "section" && attr("data-brisa-bibliography").is_some() {
            if !p.ignore {
                finish(&mut out, &mut open);
                let mut title = Style::default();
                title.bold = true;
                title.size = 32;
                title.text(&mut out, &mut open, "Bibliografía");
                finish(&mut out, &mut open);
                if let Some(refs) = meta["references"].as_array() {
                    for reference in refs {
                        let line = format!(
                            "{} ({}) {}. {}",
                            reference["author"].as_str().unwrap_or_default(),
                            reference["year"].as_str().unwrap_or_default(),
                            reference["title"].as_str().unwrap_or_default(),
                            reference["source"].as_str().unwrap_or_default()
                        );
                        Style::default().text(&mut out, &mut open, &line);
                        finish(&mut out, &mut open);
                    }
                }
            }
            continue;
        }
        if tag == "hr" && raw.contains("page-break") {
            if !p.ignore {
                finish(&mut out, &mut open);
                out.push_str("<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>");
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
        stack.push((tag.to_string(), p.clone(), None));
        if matches!(tag, "style" | "script" | "head" | "template") {
            p.ignore = true
        }
        if p.ignore {
            continue;
        }
        if block(tag) {
            finish(&mut out, &mut open)
        }
        // Enlaces, marcadores, comentarios, notas y cambios.
        if tag == "a" {
            if let Some(href) = attr("href") {
                if crate::editor::valid_link(&href) {
                    if let Some(anchor) = href.strip_prefix('#') {
                        p.link_anchor = anchor.to_owned();
                    } else {
                        let rel = next_rel;
                        next_rel += 1;
                        relationships.push((
                            rel,
                            format!("{REL_NS}/hyperlink"),
                            href,
                            true,
                        ));
                        p.link_rel = format!("rId{rel}");
                    }
                    p.underline = true;
                    p.color = "245ce5".into();
                }
            }
            if let Some(name) = attr("id").or_else(|| attr("name")) {
                bookmark_id += 1;
                p.paragraph(&mut out, &mut open);
                out.push_str(&format!(
                    r#"<w:bookmarkStart w:id="{bookmark_id}" w:name="{}"/>"#,
                    html_escape::encode_double_quoted_attribute(&name)
                ));
                if let Some(last) = stack.last_mut() {
                    last.2 = Some(("bookmark".into(), bookmark_id));
                }
            }
        }
        if let Some(comment_id) = attr("data-comment") {
            let numeric = meta["comments"]
                .as_array()
                .and_then(|comments| {
                    comments
                        .iter()
                        .position(|comment| comment["id"].as_str() == Some(&comment_id))
                })
                .map(|index| index + 1)
                .unwrap_or(1);
            p.paragraph(&mut out, &mut open);
            out.push_str(&format!(r#"<w:commentRangeStart w:id="{numeric}"/>"#));
            p.highlight = true;
            if let Some(last) = stack.last_mut() {
                last.2 = Some(("comment".into(), numeric));
            }
        }
        if tag == "sup" {
            if let Some(note) = attr("data-footnote") {
                footnotes.push(note);
                p.footnote = footnotes.len() + 1;
            }
        }
        match tag {
            "table" => {
                ensure!(table.is_none(), "No se admiten tablas anidadas.");
                out.push_str(r#"<w:tbl><w:tblPr><w:tblW w:w="5000" w:type="pct"/><w:tblBorders>"#);
                for edge in ["top", "left", "bottom", "right", "insideH", "insideV"] {
                    out.push_str(&format!(
                        r#"<w:{edge} w:val="single" w:sz="6" w:color="A9B7CF"/>"#
                    ));
                }
                out.push_str("</w:tblBorders></w:tblPr>");
                table = Some((out.len(), 0, Vec::new()));
            }
            "tr" if table.is_some() => {
                out.push_str("<w:tr>");
                if let Some((_, col, _)) = &mut table {
                    *col = 0;
                }
            }
            "td" | "th" if table.is_some() => {
                let rowspan = attr("rowspan")
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 50);
                let colspan = attr("colspan")
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 12);
                if let Some((_, col, pending)) = &mut table {
                    while pending.get(*col).copied().unwrap_or(0) > 0 {
                        out.push_str(
                            "<w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>",
                        );
                        *col += 1;
                    }
                    if pending.len() < *col + colspan {
                        pending.resize(*col + colspan, 0);
                    }
                    if rowspan > 1 {
                        for slot in pending.iter_mut().skip(*col).take(colspan) {
                            *slot = rowspan - 1;
                        }
                    }
                    *col += colspan;
                }
                out.push_str("<w:tc>");
                if colspan > 1 || rowspan > 1 {
                    out.push_str("<w:tcPr>");
                    if colspan > 1 {
                        out.push_str(&format!(r#"<w:gridSpan w:val="{colspan}"/>"#));
                    }
                    if rowspan > 1 {
                        out.push_str(r#"<w:vMerge w:val="restart"/>"#);
                    }
                    out.push_str("</w:tcPr>");
                }
                if tag == "th" {
                    p.bold = true;
                }
            }
            "mark" => p.highlight = true,
            "sup" => p.vertical = "superscript",
            "sub" => p.vertical = "subscript",
            "b" | "strong" => p.bold = true,
            "i" | "em" => p.italic = true,
            "u" => p.underline = true,
            "s" | "strike" => p.strike = true,
            "ins" => {
                p.change = 1;
                p.underline = true;
                p.color = "148246".into();
            }
            "del" => {
                p.change = 2;
                p.strike = true;
                p.color = "c34030".into();
            }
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
        for a in attrs.captures_iter(raw) {
            let v = (2..=4).find_map(|i| a.get(i)).unwrap().as_str();
            if a[1].eq_ignore_ascii_case("style") {
                for pair in v.split(';') {
                    if let Some((key, val)) = pair.split_once(':') {
                        p.attr(key.trim(), val.trim())
                    }
                }
            } else {
                p.attr(&a[1].to_ascii_lowercase(), v)
            }
        }
    }
    finish(&mut out, &mut open);
    ensure!(table.is_none(), "Hay una tabla sin cerrar.");
    if out.ends_with("<w:body>") || out.ends_with("</w:tbl>") {
        out.push_str("<w:p/>")
    }
    out.push_str(&sect_pr(
        &setup,
        &format!("rId{header_rel}"),
        &format!("rId{footer_rel}"),
    ));
    out.push_str("</w:body></w:document>");
    ensure!(out.len() <= MAX, "El documento supera los 10 MiB.");

    let comments = meta["comments"].as_array().cloned().unwrap_or_default();
    let mut types = String::from(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="jpeg" ContentType="image/jpeg"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/header1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/><Override PartName="/word/footer1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"/>"#,
    );
    if !footnotes.is_empty() {
        types.push_str(r#"<Override PartName="/word/footnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"/>"#);
        let rel = next_rel;
        next_rel += 1;
        relationships.push((rel, format!("{REL_NS}/footnotes"), "footnotes.xml".into(), false));
    }
    if !comments.is_empty() {
        types.push_str(r#"<Override PartName="/word/comments.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/>"#);
        let rel = next_rel;
        next_rel += 1;
        relationships.push((rel, format!("{REL_NS}/comments"), "comments.xml".into(), false));
    }
    types.push_str("</Types>");

    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let mut write_part = |zip: &mut ZipWriter<Cursor<Vec<u8>>>,
                          name: &str,
                          data: &[u8]|
     -> Result<()> {
        zip.start_file(
            name,
            FileOptions::default().compression_method(CompressionMethod::Deflated),
        )?;
        zip.write_all(data)?;
        Ok(())
    };
    write_part(&mut zip, "[Content_Types].xml", types.as_bytes())?;
    write_part(&mut zip, "_rels/.rels", RELS.as_bytes())?;
    write_part(&mut zip, "word/document.xml", out.as_bytes())?;
    write_part(
        &mut zip,
        "word/header1.xml",
        header_footer_xml("hdr", &setup.header, false).as_bytes(),
    )?;
    write_part(
        &mut zip,
        "word/footer1.xml",
        header_footer_xml("ftr", &setup.footer, true).as_bytes(),
    )?;
    if !footnotes.is_empty() {
        let mut xml = format!(r#"<w:footnotes xmlns:w="{WORD}" xmlns:r="{REL_NS}">"#);
        xml.push_str(r#"<w:footnote w:type="separator" w:id="0"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="1"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>"#);
        for (index, note) in footnotes.iter().enumerate() {
            xml.push_str(&format!(
                r#"<w:footnote w:id="{}"><w:p><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p></w:footnote>"#,
                index + 2,
                escape(note)
            ));
        }
        xml.push_str("</w:footnotes>");
        write_part(&mut zip, "word/footnotes.xml", xml.as_bytes())?;
    }
    if !comments.is_empty() {
        let mut xml = format!(r#"<w:comments xmlns:w="{WORD}" xmlns:r="{REL_NS}">"#);
        for (index, comment) in comments.iter().enumerate() {
            let mut text = comment["text"].as_str().unwrap_or_default().to_owned();
            if let Some(replies) = comment["replies"].as_array() {
                for reply in replies {
                    if let Some(reply) = reply.as_str() {
                        text.push_str(&format!("\n↳ {reply}"));
                    }
                }
            }
            xml.push_str(&format!(
                r#"<w:comment w:id="{}" w:author="{}" w:date="2026-01-01T00:00:00Z"><w:p><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p></w:comment>"#,
                index + 1,
                html_escape::encode_double_quoted_attribute(
                    comment["author"].as_str().unwrap_or("Brisa")
                ),
                escape(&text)
            ));
        }
        xml.push_str("</w:comments>");
        write_part(&mut zip, "word/comments.xml", xml.as_bytes())?;
    }
    for (_, picture) in &pictures {
        zip.start_file(
            format!("word/{}", picture.filename),
            FileOptions::default().compression_method(CompressionMethod::Stored),
        )?;
        zip.write_all(&picture.bytes)?;
    }
    let mut rels = String::from(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    for (id, kind, target, external) in relationships {
        rels.push_str(&format!(
            r#"<Relationship Id="rId{id}" Type="{kind}" Target="{}"{} />"#,
            html_escape::encode_double_quoted_attribute(&target),
            if external {
                r#" TargetMode="External""#
            } else {
                ""
            }
        ));
    }
    rels.push_str("</Relationships>");
    write_part(&mut zip, "word/_rels/document.xml.rels", rels.as_bytes())?;
    Ok(B64.encode(zip.finish()?.into_inner()))
}
fn prop<'a, 'b>(node: roxmltree::Node<'a, 'b>, key: &str) -> &'a str {
    node.children()
        .find(|c| c.has_tag_name((WORD, key)))
        .map(|c| c.attribute((WORD, "val")).unwrap_or("1"))
        .unwrap_or("")
}
fn image_links(
    zip: &mut ZipArchive<Cursor<Vec<u8>>>,
) -> Result<std::collections::HashMap<String, String>> {
    let mut links = std::collections::HashMap::new();
    let Ok(file) = zip.by_name("word/_rels/document.xml.rels") else {
        return Ok(links);
    };
    let mut xml = String::new();
    file.take(1024 * 1024 + 1).read_to_string(&mut xml)?;
    ensure!(xml.len() <= 1024 * 1024, "Hay demasiadas relaciones.");
    let doc = roxmltree::Document::parse(&xml)?;
    for item in doc.root_element().children().filter(|n| n.is_element()) {
        if item.attribute("TargetMode") == Some("External")
            || !item.attribute("Type").unwrap_or("").ends_with("/image")
        {
            continue;
        }
        if let (Some(id), Some(path)) = (item.attribute("Id"), item.attribute("Target")) {
            let path = path.strip_prefix("/word/").unwrap_or(path);
            if path.starts_with("media/") && !path.contains("..") {
                links.insert(id.to_string(), format!("word/{path}"));
            }
        }
    }
    Ok(links)
}
fn import_picture(
    node: roxmltree::Node<'_, '_>,
    zip: &mut ZipArchive<Cursor<Vec<u8>>>,
    links: &std::collections::HashMap<String, String>,
    budget: &mut usize,
) -> Result<Option<String>> {
    let Some(path) = node
        .descendants()
        .find(|n| n.has_tag_name((DRAWING, "blip")))
        .and_then(|b| b.attribute((REL_NS, "embed")))
        .and_then(|id| links.get(id))
    else {
        return Ok(None);
    };
    let Ok(file) = zip.by_name(path) else {
        return Ok(None);
    };
    ensure!(
        file.size() <= *budget as u64,
        "Las imágenes superan el límite del documento."
    );
    let mut bytes = Vec::new();
    file.take(*budget as u64 + 1).read_to_end(&mut bytes)?;
    *budget = budget
        .checked_sub(bytes.len())
        .context("Imágenes demasiado grandes.")?;
    let Some((kind, w, _)) = dimensions(&bytes) else {
        return Ok(None);
    };
    let width = node
        .descendants()
        .find(|n| n.has_tag_name((WP, "extent")))
        .and_then(|n| n.attribute("cx"))
        .and_then(|v| v.parse::<u64>().ok())
        .map(|emu| emu / 9525)
        .unwrap_or(w as u64)
        .clamp(1, 1200);
    let crop = node
        .descendants()
        .find(|n| n.has_tag_name((DRAWING, "srcRect")))
        .map(|n| {
            ["l", "t", "r", "b"]
                .iter()
                .map(|key| {
                    n.attribute(*key)
                        .and_then(|value| value.parse::<f32>().ok())
                        .unwrap_or(0.)
                        / 1000.
                })
                .collect::<Vec<_>>()
        })
        .filter(|values| values.iter().any(|value| *value > 0.));
    let caption = node
        .descendants()
        .find(|n| n.has_tag_name((WP, "docPr")))
        .and_then(|n| n.attribute("descr"))
        .unwrap_or_default();
    Ok(Some(format!(
        r#"<img width="{width}"{}{} src="data:image/{kind};base64,{}"/>"#,
        if caption.is_empty() {
            String::new()
        } else {
            format!(
                r#" data-caption="{}""#,
                html_escape::encode_double_quoted_attribute(caption)
            )
        },
        crop.map(|values| format!(
            r#" data-crop="{:.0},{:.0},{:.0},{:.0}""#,
            values[0], values[1], values[2], values[3]
        ))
        .unwrap_or_default(),
        B64.encode(bytes)
    )))
}

fn import_table(node: roxmltree::Node<'_, '_>, out: &mut String) -> Result<()> {
    out.push_str("<table>");
    for row in node.children().filter(|n| n.has_tag_name((WORD, "tr"))) {
        out.push_str("<tr>");
        for cell in row.children().filter(|n| n.has_tag_name((WORD, "tc"))) {
            let tc_pr = cell.children().find(|n| n.has_tag_name((WORD, "tcPr")));
            let vmerge = tc_pr.and_then(|pr| {
                pr.children()
                    .find(|n| n.has_tag_name((WORD, "vMerge")))
                    .map(|n| n.attribute((WORD, "val")).unwrap_or("").to_owned())
            });
            if vmerge.as_deref() == Some("") {
                continue;
            }
            let grid_span = tc_pr
                .and_then(|pr| pr.children().find(|n| n.has_tag_name((WORD, "gridSpan"))))
                .and_then(|n| n.attribute((WORD, "val")))
                .unwrap_or("1");
            // El rowspan real se reconstruye contando continuaciones en la
            // misma columna; aquí se conserva al menos el colspan y se marca
            // el inicio de combinación vertical.
            if grid_span != "1" || vmerge.is_some() {
                out.push_str(&format!(
                    r#"<td colspan="{grid_span}"{}>"#,
                    if vmerge.is_some() {
                        r#" rowspan="2""#
                    } else {
                        ""
                    }
                ));
            } else {
                out.push_str("<td>");
            }
            for (idx, p) in cell
                .descendants()
                .filter(|n| n.has_tag_name((WORD, "p")))
                .enumerate()
            {
                if idx > 0 {
                    out.push('\n');
                }
                for text in p.descendants().filter(|n| n.has_tag_name((WORD, "t"))) {
                    out.push_str(&escape(text.text().unwrap_or("")));
                    ensure!(out.len() <= MAX, "La tabla es demasiado grande.");
                }
            }
            out.push_str("</td>");
        }
        out.push_str("</tr>");
    }
    out.push_str("</table>");
    Ok(())
}

fn read_part(zip: &mut ZipArchive<Cursor<Vec<u8>>>, name: &str) -> Option<String> {
    let file = zip.by_name(name).ok()?;
    if file.size() > MAX as u64 {
        return None;
    }
    let mut xml = String::new();
    file.take((MAX + 1) as u64).read_to_string(&mut xml).ok()?;
    (xml.len() <= MAX).then_some(xml)
}

fn relationships(
    zip: &mut ZipArchive<Cursor<Vec<u8>>>,
) -> std::collections::HashMap<String, (String, String, bool)> {
    let mut out = std::collections::HashMap::new();
    if let Some(xml) = read_part(zip, "word/_rels/document.xml.rels") {
        if let Ok(doc) = roxmltree::Document::parse(&xml) {
            for item in doc.root_element().children().filter(|n| n.is_element()) {
                if let (Some(id), Some(target)) =
                    (item.attribute("Id"), item.attribute("Target"))
                {
                    out.insert(
                        id.to_owned(),
                        (
                            target.to_owned(),
                            item.attribute("Type").unwrap_or_default().to_owned(),
                            item.attribute("TargetMode") == Some("External"),
                        ),
                    );
                }
            }
        }
    }
    out
}

fn part_text(zip: &mut ZipArchive<Cursor<Vec<u8>>>, name: &str) -> String {
    let Some(xml) = read_part(zip, name) else {
        return String::new();
    };
    let Ok(doc) = roxmltree::Document::parse(&xml) else {
        return String::new();
    };
    let mut out = String::new();
    for node in doc.descendants() {
        if node.has_tag_name((WORD, "instrText")) {
            let field = node.text().unwrap_or_default().trim();
            if field == "PAGE" {
                out.push_str("{page}");
            } else if field == "NUMPAGES" {
                out.push_str("{pages}");
            }
        } else if node.has_tag_name((WORD, "t")) {
            out.push_str(node.text().unwrap_or_default());
        }
    }
    out.trim().to_owned()
}

fn notes_part(
    zip: &mut ZipArchive<Cursor<Vec<u8>>>,
    name: &str,
    item_tag: &str,
) -> std::collections::HashMap<String, (String, String)> {
    let mut out = std::collections::HashMap::new();
    if let Some(xml) = read_part(zip, name) {
        if let Ok(doc) = roxmltree::Document::parse(&xml) {
            for item in doc
                .root_element()
                .children()
                .filter(|node| node.has_tag_name((WORD, item_tag)))
            {
                let Some(id) = item.attribute((WORD, "id")) else {
                    continue;
                };
                if item.attribute((WORD, "type")).is_some() {
                    continue;
                }
                let text = item
                    .descendants()
                    .filter(|node| node.has_tag_name((WORD, "t")))
                    .filter_map(|node| node.text())
                    .collect::<Vec<_>>()
                    .join("");
                out.insert(
                    id.to_owned(),
                    (
                        item.attribute((WORD, "author"))
                            .unwrap_or("Brisa")
                            .to_owned(),
                        text,
                    ),
                );
            }
        }
    }
    out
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
    let links = image_links(&mut zip)?;
    let rels = relationships(&mut zip);
    let footnotes = notes_part(&mut zip, "word/footnotes.xml", "footnote");
    let comments = notes_part(&mut zip, "word/comments.xml", "comment");
    let header = part_text(&mut zip, "word/header1.xml");
    let footer = part_text(&mut zip, "word/footer1.xml");
    let mut budget = MAX;
    let body = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name((WORD, "body")))
        .context("Falta el cuerpo del documento.")?;
    for para in body
        .descendants()
        .filter(|n| n.has_tag_name((WORD, "p")) || n.has_tag_name((WORD, "tbl")))
    {
        if para
            .ancestors()
            .skip(1)
            .any(|n| n.has_tag_name((WORD, "tbl")) || n.has_tag_name((WORD, "p")))
        {
            continue;
        }
        if para.has_tag_name((WORD, "tbl")) {
            import_table(para, &mut out)?;
            ensure!(out.len() <= MAX, "La tabla es demasiado grande.");
            continue;
        }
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
            let mut css = String::new();
            if let Some(line) = pp
                .children()
                .find(|c| {
                    c.has_tag_name((WORD, "spacing"))
                        && c.attribute((WORD, "lineRule")).unwrap_or("auto") == "auto"
                })
                .and_then(|c| c.attribute((WORD, "line")))
                .and_then(|s| s.parse::<u16>().ok())
            {
                css.push_str(&format!("line-height:{:.2};", line as f32 / 240.));
            }
            let align = prop(pp, "jc");
            if matches!(align, "left" | "right" | "center" | "both") {
                css.push_str(&format!(
                    "text-align:{};",
                    if align == "both" { "justify" } else { align }
                ));
            }
            if !css.is_empty() {
                attr = format!(r#" style="{css}""#);
            }
        }
        let task = para
            .descendants()
            .find(|n| n.has_tag_name((W14, "checked")))
            .map(|n| !matches!(n.attribute((W14, "val")), Some("0" | "false" | "off")));
        if let Some(on) = task {
            tag = "p".into();
            attr = format!(r#" data-task="{}""#, u8::from(on));
        }
        let mut images = Vec::new();
        let base = out.len();
        out.push_str(&format!("<{tag}{attr}>"));
        let start = out.len();
        if let Some(on) = task {
            out.push(if on { '☑' } else { '☐' });
        }
        for run in para.descendants().filter(|n| n.has_tag_name((WORD, "r"))) {
            if task.is_some()
                && run
                    .ancestors()
                    .take_while(|n| *n != para)
                    .any(|n| n.has_tag_name((WORD, "sdt")))
            {
                continue;
            }
            let mut s = String::new();
            for node in run
                .children()
                .filter(|n| n.tag_name().namespace() == Some(WORD))
            {
                match node.tag_name().name() {
                    "drawing" => {
                        if let Some(img) = import_picture(node, &mut zip, &links, &mut budget)? {
                            images.push(img);
                        }
                    }
                    "t" | "delText" => s.push_str(&escape(node.text().unwrap_or(""))),
                    "footnoteReference" => {
                        if let Some(id) = node.attribute((WORD, "id")) {
                            if let Some((_, note)) = footnotes.get(id) {
                                if s.is_empty() {
                                    s.push_str(&format!("{}", footnotes.len()));
                                }
                                s = format!(
                                    r#"<sup data-footnote="{}">{s}</sup>"#,
                                    html_escape::encode_double_quoted_attribute(note)
                                );
                            }
                        }
                    }
                    "br" | "cr" => s.push_str("<br>"),
                    "tab" => s.push_str("&nbsp;&nbsp;&nbsp;&nbsp;"),
                    _ => (),
                }
            }
            if s.is_empty() {
                continue;
            }
            if let Some(rp) = run.children().find(|n| n.has_tag_name((WORD, "rPr"))) {
                for (key, t) in [("b", "strong"), ("i", "em"), ("u", "u"), ("strike", "s")] {
                    if !matches!(prop(rp, key), "" | "0" | "false" | "off" | "none") {
                        s = format!("<{t}>{s}</{t}>")
                    }
                }
                let mut style = String::new();
                if let Some(font) = rp
                    .children()
                    .find(|n| n.has_tag_name((WORD, "rFonts")))
                    .and_then(|n| n.attribute((WORD, "ascii")))
                {
                    let name = font_name(font);
                    if let Some(face) = crate::fonts::FACES.iter().find(|f| f.name == name) {
                        if face.name != "Liberation Sans" {
                            style.push_str(&format!("font-family:{},{};", face.name, face.generic));
                        }
                    }
                }
                if !matches!(prop(rp, "highlight"), "" | "none") {
                    s = format!("<mark>{s}</mark>");
                }
                match prop(rp, "vertAlign") {
                    "subscript" => s = format!("<sub>{s}</sub>"),
                    "superscript" => s = format!("<sup>{s}</sup>"),
                    _ => (),
                }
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
            let ancestors: Vec<_> = run
                .ancestors()
                .take_while(|node| *node != para)
                .collect();
            if ancestors.iter().any(|node| node.has_tag_name((WORD, "ins"))) {
                s = format!("<ins>{s}</ins>");
            }
            if ancestors.iter().any(|node| node.has_tag_name((WORD, "del"))) {
                s = format!("<del>{s}</del>");
            }
            if let Some(link) = ancestors
                .iter()
                .find(|node| node.has_tag_name((WORD, "hyperlink")))
            {
                if let Some(anchor) = link.attribute((WORD, "anchor")) {
                    s = format!(
                        r##"<a href="#{}">{s}</a>"##,
                        html_escape::encode_double_quoted_attribute(anchor)
                    );
                } else if let Some(id) = link.attribute((REL_NS, "id")) {
                    if let Some((target, _, external)) = rels.get(id) {
                        if *external && crate::editor::valid_link(target) {
                            s = format!(
                                r#"<a href="{}">{s}</a>"#,
                                html_escape::encode_double_quoted_attribute(target)
                            );
                        }
                    }
                }
            }
            out.push_str(&s);
            ensure!(out.len() <= MAX, "El contenido supera los 10 MiB.");
        }
        // Marcador/comentario de todo el párrafo si los hay.
        if let Some(bookmark) = para
            .descendants()
            .find(|node| node.has_tag_name((WORD, "bookmarkStart")))
            .and_then(|node| node.attribute((WORD, "name")))
            .filter(|name| !name.starts_with('_'))
        {
            let content = out[start..].to_owned();
            out.truncate(start);
            out.push_str(&format!(
                r#"<a id="{}">{content}</a>"#,
                html_escape::encode_double_quoted_attribute(bookmark)
            ));
        }
        if let Some(comment_id) = para
            .descendants()
            .find(|node| node.has_tag_name((WORD, "commentRangeStart")))
            .and_then(|node| node.attribute((WORD, "id")))
        {
            let content = out[start..].to_owned();
            out.truncate(start);
            out.push_str(&format!(
                r#"<span data-comment="c{comment_id}">{content}</span>"#
            ));
        }
        if out.len() == start && !images.is_empty() {
            out.truncate(base);
        } else {
            if out.len() == start {
                out.push_str("<br>")
            }
            out.push_str(&format!("</{tag}>"));
        }
        for img in images {
            out.push_str(&img);
        }
        ensure!(out.len() <= MAX, "El contenido supera los 10 MiB.");
    }
    // Configuración de página y comentarios viajan como metadatos Brisa.
    let sect = body
        .descendants()
        .filter(|node| node.has_tag_name((WORD, "sectPr")))
        .last();
    let mut setup = crate::canvas::PageSetup::default();
    if let Some(sect) = sect {
        if let Some(size) = sect.children().find(|node| node.has_tag_name((WORD, "pgSz"))) {
            let width = size
                .attribute((WORD, "w"))
                .and_then(|value| value.parse::<f32>().ok())
                .unwrap_or(11906.)
                * 25.4
                / 1440.;
            let height = size
                .attribute((WORD, "h"))
                .and_then(|value| value.parse::<f32>().ok())
                .unwrap_or(16838.)
                * 25.4
                / 1440.;
            setup.landscape = width > height;
            let (short, long) = (width.min(height), width.max(height));
            setup.size = if (short - 148.).abs() < 8. {
                "A5".into()
            } else if (long - 356.).abs() < 12. {
                "Oficio".into()
            } else if (short - 216.).abs() < 8. {
                "Carta".into()
            } else {
                "A4".into()
            };
        }
        if let Some(margin) = sect
            .children()
            .find(|node| node.has_tag_name((WORD, "pgMar")))
            .and_then(|node| node.attribute((WORD, "left")))
            .and_then(|value| value.parse::<f32>().ok())
        {
            setup.margin_mm = (margin * 25.4 / 1440.).clamp(5., 60.);
        }
        if let Some(numbering) = sect
            .children()
            .find(|node| node.has_tag_name((WORD, "pgNumType")))
        {
            setup.number_start = numbering
                .attribute((WORD, "start"))
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(1);
            setup.number_format = match numbering.attribute((WORD, "fmt")) {
                Some("lowerRoman") => "roman".into(),
                Some("lowerLetter") => "alpha".into(),
                _ => "arabic".into(),
            };
        }
    }
    if !header.is_empty() {
        setup.header = header;
    }
    if !footer.is_empty() {
        setup.footer = footer;
    }
    let comment_items: Vec<serde_json::Value> = comments
        .iter()
        .map(|(id, (author, text))| {
            serde_json::json!({
                "id":format!("c{id}"),"author":author,"text":text,
                "quote":"","resolved":false,"replies":[]
            })
        })
        .collect();
    let meta = serde_json::json!({
        "setup":setup.to_json_public(),"track":false,
        "comments":comment_items,"references":[]
    });
    Ok(format!(
        "<!--brisa-document-1--><!--brisa-meta:{}--><!--brisa-block-->{out}",
        B64.encode(meta.to_string())
    ))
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
    fn native_blocks_roundtrip() -> Result<()> {
        let png = B64.encode(include_bytes!("../assets/brisa.png"));
        let image = format!(r#"<img width="220" src="data:image/png;base64,{png}"/>"#);
        let table = "<table><tr><td>Á &amp; B</td><td>Coste</td></tr><tr><td></td><td>34 €</td></tr></table>";
        let tasks = r#"<p data-task="1">☑ Hecho</p><p data-task="0">☐ Por hacer</p>"#;
        let source = format!(
            r#"<h3 style="line-height:1.50;text-align:right;">Notas</h3>{table}{image}{tasks}<p><span style="font-family:Liberation Serif,serif;">H<sub>2</sub>O</span> <mark>test</mark></p>"#
        );
        let data = pack(&source)?;
        let mut zip = ZipArchive::new(Cursor::new(B64.decode(&data)?))?;
        let mut xml = String::new();
        zip.by_name("word/document.xml")?.read_to_string(&mut xml)?;
        for native in [
            "<w:tbl>",
            "<w:drawing>",
            "<w14:checkbox>",
            "<w:rFonts",
            "<w:outlineLvl",
        ] {
            assert!(xml.contains(native), "{native}");
        }
        let round = unpack(&data)?;
        for expected in [
            table,
            image.as_str(),
            tasks,
            "<h3",
            "line-height:1.50;",
            "text-align:right;",
            "font-family:Liberation Serif,serif;",
            "<sub>2</sub>",
            "<mark>test</mark>",
        ] {
            assert!(
                round.contains(expected),
                "Falta {}",
                expected.chars().take(55).collect::<String>()
            );
        }
        Ok(())
    }

    #[test]
    fn fuentes_nuevas_roundtrip() -> Result<()> {
        let source = r#"<p><span style="font-family:Lato,sans-serif;">Hola Lato</span> <span style="font-family:IBM Plex Mono,monospace;">código</span></p>"#;
        let data = pack(source)?;
        let mut zip = ZipArchive::new(Cursor::new(B64.decode(&data)?))?;
        let mut xml = String::new();
        zip.by_name("word/document.xml")?.read_to_string(&mut xml)?;
        assert!(xml.contains(r#"w:ascii="Lato""#), "{xml}");
        assert!(xml.contains(r#"w:ascii="IBM Plex Mono""#), "{xml}");
        let round = unpack(&data)?;
        assert!(round.contains("font-family:Lato,sans-serif;"), "{round}");
        assert!(round.contains("font-family:IBM Plex Mono,monospace;"), "{round}");
        Ok(())
    }

    #[test]
    fn skip_external_images_and_reject_malformed_data() -> Result<()> {
        let round = unpack(&pack(
            r#"<p>Hola</p><img src="https://example.com/image.jpg">"#,
        )?)?;
        assert!(!round.contains("image.jpg"));
        assert!(pack(r#"<img width="500" src="data:image/jpeg;base64,AAAA"/>"#).is_err());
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
