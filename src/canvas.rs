use crate::{editor::Editor as Text, look, spell::Lang};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use eframe::egui::{self, RichText, TextEdit, TextureHandle, Ui, vec2};
use regex::Regex;
use std::{
    collections::{BTreeSet, HashMap},
    io::Cursor,
    path::Path,
    sync::Arc,
};
pub const MARKER: &str = "<!--brisa-document-1-->";
const SEP: &str = "<!--brisa-block-->";
/// Ancho de una página A4 a 96 dpi; el alto sale de la proporción √2.
const PAGE_WIDTH: f32 = 794.;
const PAGE_RATIO: f32 = 1.414_213_5;
#[derive(Clone, PartialEq)]
struct Cell {
    text: String,
    rowspan: usize,
    colspan: usize,
    hidden: bool,
}
impl Cell {
    fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            rowspan: 1,
            colspan: 1,
            hidden: false,
        }
    }
}
impl From<String> for Cell {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}
impl From<&str> for Cell {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

#[derive(Clone, PartialEq)]
pub struct PageSetup {
    pub size: String,       // A4 · A5 · Carta · Oficio
    pub landscape: bool,
    pub margin_mm: f32,
    pub header: String,
    pub footer: String,
    pub number_start: i64,
    pub number_format: String, // arabic · roman · alpha
}
impl Default for PageSetup {
    fn default() -> Self {
        Self {
            size: "A4".into(),
            landscape: false,
            margin_mm: 20.,
            header: String::new(),
            footer: "Página {page} de {pages}".into(),
            number_start: 1,
            number_format: "arabic".into(),
        }
    }
}
impl PageSetup {
    pub fn dimensions_mm(&self) -> (f32, f32) {
        let (w, h) = match self.size.as_str() {
            "A5" => (148., 210.),
            "Carta" => (216., 279.),
            "Oficio" => (216., 356.),
            _ => (210., 297.),
        };
        if self.landscape { (h, w) } else { (w, h) }
    }
    pub fn to_json_public(&self) -> serde_json::Value {
        self.to_json()
    }
    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "size":self.size,"landscape":self.landscape,"margin_mm":self.margin_mm,
            "header":self.header,"footer":self.footer,
            "number_start":self.number_start,"number_format":self.number_format
        })
    }
    pub fn from_json_public(value: &serde_json::Value) -> Self {
        Self::from_json(value)
    }
    fn from_json(value: &serde_json::Value) -> Self {
        let mut setup = Self::default();
        if let Some(size) = value["size"].as_str() {
            if matches!(size, "A4" | "A5" | "Carta" | "Oficio") {
                setup.size = size.into();
            }
        }
        setup.landscape = value["landscape"] == true;
        if let Some(margin) = value["margin_mm"].as_f64() {
            setup.margin_mm = (margin as f32).clamp(5., 60.);
        }
        if let Some(header) = value["header"].as_str() {
            setup.header = header.chars().take(300).collect();
        }
        if let Some(footer) = value["footer"].as_str() {
            setup.footer = footer.chars().take(300).collect();
        }
        setup.number_start = value["number_start"].as_i64().unwrap_or(1).clamp(0, 10000);
        if let Some(format) = value["number_format"].as_str() {
            if matches!(format, "arabic" | "roman" | "alpha") {
                setup.number_format = format.into();
            }
        }
        setup
    }
    pub fn page_label(&self, index: usize, total: usize, title: &str) -> (String, String) {
        let number = self.number_start + index as i64;
        let formatted = match self.number_format.as_str() {
            "roman" => roman(number.max(1) as usize).to_lowercase(),
            "alpha" => {
                let mut n = number.max(1) as usize;
                let mut out = String::new();
                while n > 0 {
                    n -= 1;
                    out.insert(0, (b'a' + (n % 26) as u8) as char);
                    n /= 26;
                }
                out
            }
            _ => number.to_string(),
        };
        let render = |template: &str| {
            template
                .replace("{page}", &formatted)
                .replace("{pages}", &total.to_string())
                .replace("{title}", title)
                .replace("{date}", &chrono::Local::now().format("%d/%m/%Y").to_string())
        };
        (render(&self.header), render(&self.footer))
    }
}

fn roman(mut number: usize) -> String {
    let mut out = String::new();
    for (value, glyph) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while number >= value {
            out.push_str(glyph);
            number -= value;
        }
    }
    out
}

#[derive(Clone, PartialEq)]
struct DocComment {
    id: String,
    author: String,
    text: String,
    quote: String,
    resolved: bool,
    replies: Vec<String>,
}

#[derive(Clone, PartialEq)]
struct Reference {
    key: String,
    author: String,
    title: String,
    year: String,
    source: String,
}

#[derive(Clone)]
enum Block {
    Text(Text),
    Table(Vec<Vec<Cell>>),
    Task(bool, String),
    PageBreak,
    SectionBreak(PageSetup),
    Toc,
    Bibliography,
    Picture {
        data: Arc<str>,
        width: u32,
        x: f32,
        y: f32,
        caption: String,
        crop: [f32; 4], // izquierda, arriba, derecha, abajo en %
        texture: Option<TextureHandle>,
        failed: bool,
    },
}
fn escape(s: &str) -> String {
    html_escape::encode_text(s).into_owned()
}
fn decode(s: &str) -> String {
    html_escape::decode_html_entities(s).into_owned()
}
fn raster(bytes: &[u8]) -> Result<image::DynamicImage> {
    let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    ensure!(
        matches!(
            reader.format(),
            Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)
        ),
        "Elige un archivo PNG o JPEG"
    );
    let (w, h) = reader.into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && w <= 12000 && h <= 12000 && u64::from(w) * u64::from(h) <= 32_000_000,
        "La imagen excede los 32 megapíxeles o 12 000 px de lado"
    );
    let pic = image::load_from_memory(bytes)?;
    Ok(if w > 1800 || h > 1800 {
        pic.thumbnail(1800, 1800)
    } else {
        pic
    })
}
impl Block {
    fn image(bytes: &[u8]) -> Result<Self> {
        let pic = raster(bytes)?;
        let mut out = Cursor::new(Vec::new());
        let (extension, format) = if pic.color().has_alpha() {
            ("png", image::ImageFormat::Png)
        } else {
            ("jpeg", image::ImageFormat::Jpeg)
        };
        pic.write_to(&mut out, format)?;
        ensure!(
            out.position() <= 8_000_000,
            "La imagen supera 8 MB tras optimizarla"
        );
        Ok(Self::Picture {
            data: Arc::from(format!(
                "data:image/{extension};base64,{}",
                B64.encode(out.into_inner())
            )),
            width: pic.width().clamp(60, 540),
            x: 0.,
            y: 0.,
            caption: String::new(),
            crop: [0.; 4],
            texture: None,
            failed: false,
        })
    }
    fn html(&self, safe: bool) -> String {
        match self {
            Self::Text(t) => {
                if safe {
                    t.safe_html()
                } else {
                    t.html()
                }
            }
            Self::Task(done, t) => format!(
                r#"<p data-task="{}">{} {}</p>"#,
                *done as u8,
                if *done { '☑' } else { '☐' },
                escape(t)
            ),
            Self::Table(rows) => {
                let mut out = String::from("<table>");
                for row in rows {
                    out.push_str("<tr>");
                    for cell in row {
                        if cell.hidden {
                            continue;
                        }
                        out.push_str("<td");
                        if cell.rowspan > 1 {
                            out.push_str(&format!(r#" rowspan="{}""#, cell.rowspan));
                        }
                        if cell.colspan > 1 {
                            out.push_str(&format!(r#" colspan="{}""#, cell.colspan));
                        }
                        out.push_str(&format!(">{}</td>", escape(&cell.text)));
                    }
                    out.push_str("</tr>")
                }
                out + "</table>"
            }
            Self::SectionBreak(setup) => format!(
                r#"<hr data-brisa-section="{}" style="page-break-after: always;">"#,
                B64.encode(setup.to_json().to_string())
            ),
            Self::Toc => r#"<nav data-brisa-toc="1"></nav>"#.to_string(),
            Self::Bibliography => r#"<section data-brisa-bibliography="1"></section>"#.to_string(),
            Self::PageBreak => "<hr style=\"page-break-after: always;\">".to_string(),
            Self::Picture {
                data,
                width,
                x,
                y,
                caption,
                crop,
                ..
            } => {
                let mut out = format!(r#"<img width="{width}""#);
                let x = x.round() as i32;
                let y = y.round() as i32;
                if x != 0 || y != 0 {
                    out.push_str(&format!(r#" data-x="{x}" data-y="{y}""#));
                }
                if !caption.is_empty() {
                    out.push_str(&format!(
                        r#" data-caption="{}""#,
                        html_escape::encode_double_quoted_attribute(caption)
                    ));
                }
                if crop.iter().any(|value| *value > 0.) {
                    out.push_str(&format!(
                        r#" data-crop="{:.0},{:.0},{:.0},{:.0}""#,
                        crop[0], crop[1], crop[2], crop[3]
                    ));
                }
                out.push_str(&format!(r#" src="{data}"/>"#));
                out
            }
        }
    }
    fn plain(&self) -> String {
        match self {
            Self::Text(t) => t.text(),
            Self::Task(done, t) => format!("{} {t}", if *done { "[x]" } else { "[ ]" }),
            Self::Table(rows) => rows
                .iter()
                .map(|r| {
                    r.iter()
                        .filter(|cell| !cell.hidden)
                        .map(|cell| cell.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\t")
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Self::PageBreak | Self::SectionBreak(_) => "\u{c}".into(),
            Self::Toc => "[Índice]".into(),
            Self::Bibliography => "[Bibliografía]".into(),
            Self::Picture { caption, .. } => {
                if caption.is_empty() {
                    "[Imagen]".into()
                } else {
                    format!("[Imagen: {caption}]")
                }
            }
        }
    }
}
fn same_blocks(a: &[Block], b: &[Block]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).all(|(x, y)| match (x, y) {
        (Block::Text(a), Block::Text(b)) => a.html() == b.html(),
        (Block::Table(a), Block::Table(b)) => a == b,
        (Block::Task(ad, at), Block::Task(bd, bt)) => ad == bd && at == bt,
        (Block::PageBreak, Block::PageBreak) => true,
        (Block::SectionBreak(a), Block::SectionBreak(b)) => a == b,
        (Block::Toc, Block::Toc) => true,
        (Block::Bibliography, Block::Bibliography) => true,
        (
            Block::Picture {
                data: ad,
                width: aw,
                x: ax,
                y: ay,
                caption: ac,
                crop: acrop,
                ..
            },
            Block::Picture {
                data: bd,
                width: bw,
                x: bx,
                y: by,
                caption: bc,
                crop: bcrop,
                ..
            },
        ) => {
            Arc::ptr_eq(ad, bd)
                && aw == bw
                && ax == bx
                && ay == by
                && ac == bc
                && acrop == bcrop
        }
        _ => false,
    })
}
pub struct Editor {
    blocks: Vec<Block>,
    active: usize,
    cols: usize,
    rows: usize,
    margin: i8,
    warning: String,
    removed: Option<(usize, Block)>,
    words: usize,
    chars: usize,
    focus: Option<usize>,
    undo: Vec<Vec<Block>>,
    redo: Vec<Vec<Block>>,
    pointer_down: bool,
    gesture_recorded: bool,
    lang: Lang,
    spell_on: bool,
    ignored: BTreeSet<String>,
    spell_open: bool,
    zoom: f32,
    page_count: usize,
    visible_page: usize,
    cursor_page: Option<(usize,usize)>,
    suggestions: HashMap<(Lang, String), Vec<String>>,
    setup: PageSetup,
    comments: Vec<DocComment>,
    references: Vec<Reference>,
    track_changes: bool,
    personal: BTreeSet<String>,
    pub pending_personal_word: Option<String>,
    search_open: bool,
    outline_open: bool,
    page_open: bool,
    comments_open: bool,
    references_open: bool,
    find_text: String,
    replace_text: String,
    find_case: bool,
    find_whole: bool,
    find_regex: bool,
    find_index: usize,
    link_text: String,
    bookmark_text: String,
    footnote_text: String,
    comment_text: String,
    comment_author: String,
    reference_key: String,
    reference_author: String,
    reference_title: String,
    reference_year: String,
    reference_source: String,
    active_cell: (usize, usize),
    document_title: String,
}
impl Editor {
    pub fn new(html: &str) -> Self {
        let mut blocks = vec![];
        let special = Regex::new(r#"(?s)<table>.*?</table>|<img\b[^>]*\bwidth="[0-9]+"[^>]*\bsrc="data:image/(?:jpeg|png);base64,[A-Za-z0-9+/=]+"[^>]*/>|<p data-task="[01]">[☑☐] [^<]*</p>|<hr[^>]*page-break-after[^>]*>|<nav data-brisa-toc="1"></nav>|<section data-brisa-bibliography="1"></section>"#).unwrap();
        let attrs = Regex::new(r#"([a-z-]+)="([^"]*)""#).unwrap();
        let cell = Regex::new(r#"(?s)<td([^>]*)>([^<]*)</td>"#).unwrap();
        let mut text_count = 0;
        let mut images = 0;
        let mut cells = 0;
        let html = html
            .split_once("<body><!--brisa-document-1-->")
            .map(|(_, tail)| tail.split_once("</body>").map_or(tail, |(body, _)| body))
            .unwrap_or(html);
        // Metadatos del documento: idioma del corrector, si está activo y
        // palabras ignoradas. Viajan en un comentario tras el marcador.
        let mut lang = Lang::default();
        let mut spell_on = true;
        let mut ignored = BTreeSet::new();
        let mut setup = PageSetup::default();
        let mut comments = Vec::new();
        let mut references = Vec::new();
        let mut track_changes = false;
        let mut body = html.trim_start_matches(MARKER);
        if let Some(rest) = body.strip_prefix("<!--brisa-lang:") {
            if let Some((meta, tail)) = rest.split_once("-->") {
                for part in meta.split(';') {
                    if let Some(code) = part.strip_prefix("lang=") {
                        lang = Lang::from_code(code).unwrap_or_default();
                    } else if let Some(on) = part.strip_prefix("spell=") {
                        spell_on = on != "0";
                    } else if let Some(words) = part.strip_prefix("ignore=") {
                        ignored = words
                            .split(',')
                            .filter(|w| !w.is_empty())
                            .map(str::to_string)
                            .collect();
                    } else if let Some(found) = Lang::from_code(part) {
                        lang = found;
                    }
                }
                body = tail.strip_prefix(SEP).unwrap_or(tail);
            }
        }
        if let Some(rest) = body.strip_prefix("<!--brisa-meta:") {
            if let Some((encoded, tail)) = rest.split_once("-->") {
                if let Ok(bytes) = B64.decode(encoded.trim()) {
                    if let Ok(meta) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                        setup = PageSetup::from_json(&meta["setup"]);
                        track_changes = meta["track"] == true;
                        if let Some(items) = meta["comments"].as_array() {
                            comments = items
                                .iter()
                                .map(|item| DocComment {
                                    id: item["id"].as_str().unwrap_or_default().into(),
                                    author: item["author"].as_str().unwrap_or_default().into(),
                                    text: item["text"].as_str().unwrap_or_default().into(),
                                    quote: item["quote"].as_str().unwrap_or_default().into(),
                                    resolved: item["resolved"] == true,
                                    replies: item["replies"]
                                        .as_array()
                                        .map(|replies| {
                                            replies
                                                .iter()
                                                .filter_map(|reply| {
                                                    reply.as_str().map(str::to_owned)
                                                })
                                                .collect()
                                        })
                                        .unwrap_or_default(),
                                })
                                .collect();
                        }
                        if let Some(items) = meta["references"].as_array() {
                            references = items
                                .iter()
                                .map(|item| Reference {
                                    key: item["key"].as_str().unwrap_or_default().into(),
                                    author: item["author"].as_str().unwrap_or_default().into(),
                                    title: item["title"].as_str().unwrap_or_default().into(),
                                    year: item["year"].as_str().unwrap_or_default().into(),
                                    source: item["source"].as_str().unwrap_or_default().into(),
                                })
                                .collect();
                        }
                    }
                }
                body = tail.strip_prefix(SEP).unwrap_or(tail);
            }
        }
        for fragment in body.split(SEP) {
            let mut pos = 0;
            for m in special.find_iter(fragment) {
                if blocks.len() >= 1024 {
                    break;
                }
                let raw = m.as_str();
                let block = if raw.starts_with("<table>") {
                    let mut rows: Vec<Vec<Cell>> = Vec::new();
                    for row_html in raw.split("</tr>") {
                        let parsed: Vec<Cell> = cell
                            .captures_iter(row_html)
                            .map(|capture| {
                                let attrs = &capture[1];
                                let span = |name: &str| {
                                    Regex::new(&format!(r#"{name}="([0-9]+)""#))
                                        .unwrap()
                                        .captures(attrs)
                                        .and_then(|found| found[1].parse::<usize>().ok())
                                        .unwrap_or(1)
                                        .clamp(1, 50)
                                };
                                Cell {
                                    text: decode(&capture[2]),
                                    rowspan: span("rowspan"),
                                    colspan: span("colspan"),
                                    hidden: false,
                                }
                            })
                            .collect();
                        if !parsed.is_empty() {
                            rows.push(parsed);
                        }
                    }
                    // Expande la rejilla con celdas ocultas bajo las combinadas.
                    let width = rows
                        .iter()
                        .map(|row| row.iter().map(|cell| cell.colspan).sum::<usize>())
                        .max()
                        .unwrap_or(0);
                    let mut grid: Vec<Vec<Cell>> =
                        vec![vec![Cell::new(""); width]; rows.len()];
                    for row in &mut grid {
                        for cell in row {
                            cell.hidden = true;
                        }
                    }
                    for (r, row) in rows.into_iter().enumerate() {
                        let mut c = 0;
                        for cell in row {
                            while c < width && !grid[r][c].hidden {
                                c += 1;
                            }
                            if c >= width {
                                break;
                            }
                            for dr in 0..cell.rowspan {
                                for dc in 0..cell.colspan {
                                    if r + dr < grid.len() && c + dc < width {
                                        grid[r + dr][c + dc].hidden = true;
                                    }
                                }
                            }
                            grid[r][c] = cell.clone();
                            c += cell.colspan;
                        }
                    }
                    let rows = grid;
                    cells += rows.iter().map(Vec::len).sum::<usize>();
                    if cells > 10000
                        || rows.is_empty()
                        || rows.iter().any(|r| r.len() != rows[0].len())
                    {
                        continue;
                    }
                    Block::Table(rows)
                } else if raw.starts_with("<img") {
                    images += 1;
                    let mut data = String::new();
                    let (mut width, mut x, mut y) = (420u32, 0f32, 0f32);
                    let mut caption = String::new();
                    let mut crop = [0f32; 4];
                    for a in attrs.captures_iter(raw) {
                        let value = &a[2];
                        match &a[1] {
                            "src" => data = value.into(),
                            "width" => {
                                width = value.parse::<u32>().unwrap_or(420).clamp(40, 700)
                            }
                            "data-x" => x = value.parse::<f32>().unwrap_or(0.),
                            "data-y" => y = value.parse::<f32>().unwrap_or(0.),
                            "data-caption" => caption = decode(value),
                            "data-crop" => {
                                for (slot, part) in crop.iter_mut().zip(value.split(',')) {
                                    *slot = part.parse::<f32>().unwrap_or(0.).clamp(0., 45.);
                                }
                            }
                            _ => (),
                        }
                    }
                    Block::Picture {
                        data: Arc::from(data),
                        width,
                        x,
                        y,
                        caption,
                        crop,
                        texture: None,
                        failed: images > 24,
                    }
                } else if raw.starts_with("<nav") {
                    Block::Toc
                } else if raw.starts_with("<section") {
                    Block::Bibliography
                } else if raw.starts_with("<hr") && raw.contains("data-brisa-section") {
                    let encoded = attrs
                        .captures_iter(raw)
                        .find(|a| &a[1] == "data-brisa-section")
                        .map(|a| a[2].to_owned())
                        .unwrap_or_default();
                    let setup = B64
                        .decode(encoded)
                        .ok()
                        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                        .map(|value| PageSetup::from_json(&value))
                        .unwrap_or_default();
                    Block::SectionBreak(setup)
                } else if raw.starts_with("<hr") {
                    Block::PageBreak
                } else {
                    Block::Task(
                        raw.contains("data-task=\"1\""),
                        decode(
                            raw.split_once("> ")
                                .or_else(|| raw.split_once("☑ "))
                                .or_else(|| raw.split_once("☐ "))
                                .unwrap()
                                .1
                                .trim_end_matches("</p>"),
                        ),
                    )
                };
                if m.start() > pos {
                    blocks.push(Block::Text(Text::new(&fragment[pos..m.start()])));
                    text_count += 1
                }
                blocks.push(block);
                pos = m.end()
            }
            if pos < fragment.len() || fragment.is_empty() {
                blocks.push(Block::Text(Text::new(&fragment[pos..])));
                text_count += 1
            }
        }
        if text_count == 0 || !matches!(blocks.last(), Some(Block::Text(_))) {
            blocks.push(Block::Text(Text::new("")))
        }
        let active = blocks
            .iter()
            .position(|b| matches!(b, Block::Text(_)))
            .unwrap();
        let margin = (setup.margin_mm * 96. / 25.4).round().clamp(18., 120.) as i8;
        let mut ed = Self {
            blocks,
            active,
            cols: 3,
            rows: 3,
            margin,
            warning: String::new(),
            removed: None,
            words: 0,
            chars: 0,
            focus: None,
            undo: Vec::new(),
            redo: Vec::new(),
            pointer_down: false,
            gesture_recorded: false,
            lang,
            spell_on,
            ignored,
            spell_open: false,
            zoom: 1.,
            page_count: 1,
            visible_page: 0,
            cursor_page: None,
            suggestions: HashMap::new(),
            setup,
            comments,
            references,
            track_changes,
            personal: BTreeSet::new(),
            pending_personal_word: None,
            search_open: false,
            outline_open: false,
            page_open: false,
            comments_open: false,
            references_open: false,
            find_text: String::new(),
            replace_text: String::new(),
            find_case: false,
            find_whole: false,
            find_regex: false,
            find_index: 0,
            link_text: String::new(),
            bookmark_text: String::new(),
            footnote_text: String::new(),
            comment_text: String::new(),
            comment_author: String::new(),
            reference_key: String::new(),
            reference_author: String::new(),
            reference_title: String::new(),
            reference_year: String::new(),
            reference_source: String::new(),
            active_cell: (0, 0),
            document_title: String::new(),
        };
        for block in &mut ed.blocks {
            if let Block::Text(text) = block {
                text.set_track_changes(ed.track_changes);
            }
        }
        ed.recount();
        ed
    }
    fn recount(&mut self) {
        let t = self.text();
        self.words = t.split_whitespace().count();
        self.chars = t.chars().count()
    }
    fn remember(&mut self, snapshot: Vec<Block>) {
        if self.undo.len() >= 40 {
            self.undo.remove(0);
        }
        self.undo.push(snapshot);
        self.redo.clear();
    }
    fn undo_once(&mut self) {
        if let Some(previous) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.blocks, previous));
            self.active = self.active.min(self.blocks.len().saturating_sub(1));
            self.focus = None;
            self.removed = None;
        }
    }
    fn redo_once(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.blocks, next));
            self.active = self.active.min(self.blocks.len().saturating_sub(1));
            self.focus = None;
            self.removed = None;
        }
    }
    pub fn text(&self) -> String {
        self.blocks
            .iter()
            .map(Block::plain)
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn headings(&self) -> Vec<(usize, u8, String, usize)> {
        let mut out = Vec::new();
        for (index, block) in self.blocks.iter().enumerate() {
            if let Block::Text(text) = block {
                for (level, title, pos) in text.headings() {
                    out.push((index, level, title, pos));
                }
            }
        }
        out
    }
    fn toc_html(&self) -> String {
        let mut out = String::from("<nav><h2>Índice</h2><ul>");
        for (_, level, title, _) in self.headings() {
            let slug: String = title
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
            out.push_str(&format!(
                r##"<li style="margin-left:{}px"><a href="#{}">{}</a></li>"##,
                (level.saturating_sub(1) as usize) * 18,
                html_escape::encode_double_quoted_attribute(&slug),
                escape(&title)
            ));
        }
        out + "</ul></nav>"
    }
    fn bibliography_html(&self) -> String {
        let mut refs = self.references.clone();
        refs.sort_by(|a, b| a.author.to_lowercase().cmp(&b.author.to_lowercase()));
        let mut out = String::from("<section><h2>Bibliografía</h2><ol>");
        for reference in refs {
            out.push_str(&format!(
                "<li id=\"ref-{}\"><strong>{}</strong> ({}) <em>{}</em>. {}</li>",
                html_escape::encode_double_quoted_attribute(&reference.key),
                escape(&reference.author),
                escape(&reference.year),
                escape(&reference.title),
                escape(&reference.source)
            ));
        }
        out + "</ol></section>"
    }
    fn footnotes_html(&self) -> String {
        let notes: Vec<String> = self
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Text(text) => Some(text.footnotes()),
                _ => None,
            })
            .flatten()
            .collect();
        if notes.is_empty() {
            return String::new();
        }
        let mut out = String::from("<hr><section><h2>Notas</h2><ol>");
        for note in notes {
            out.push_str(&format!("<li>{}</li>", escape(&note)));
        }
        out + "</ol></section>"
    }
    fn meta_json(&self) -> serde_json::Value {
        serde_json::json!({
            "setup":self.setup.to_json(),
            "track":self.track_changes,
            "comments":self.comments.iter().map(|comment| serde_json::json!({
                "id":comment.id,"author":comment.author,"text":comment.text,
                "quote":comment.quote,"resolved":comment.resolved,"replies":comment.replies
            })).collect::<Vec<_>>(),
            "references":self.references.iter().map(|reference| serde_json::json!({
                "key":reference.key,"author":reference.author,"title":reference.title,
                "year":reference.year,"source":reference.source
            })).collect::<Vec<_>>()
        })
    }
    pub fn page_setup(&self) -> PageSetup {
        self.setup.clone()
    }
    pub fn set_personal_dictionary(&mut self, words: BTreeSet<String>) {
        self.personal = words;
    }
    pub fn set_document_title(&mut self, title: &str) {
        self.document_title = title.chars().take(300).collect();
    }
    fn encode(&self, safe: bool) -> String {
        if safe {
            let mut out = format!(
                "<!--brisa-page:{}-->",
                B64.encode(self.setup.to_json().to_string())
            );
            for block in &self.blocks {
                out.push_str(&match block {
                    Block::Toc => self.toc_html(),
                    Block::Bibliography => self.bibliography_html(),
                    _ => block.html(true),
                });
            }
            out.push_str(&self.footnotes_html());
            return out;
        }
        let mut out = String::from(MARKER);
        out.push_str(&format!(
            "<!--brisa-lang:lang={};spell={};ignore={}-->",
            self.lang.code(),
            self.spell_on as u8,
            self.ignored.iter().cloned().collect::<Vec<_>>().join(",")
        ));
        out.push_str(&format!(
            "<!--brisa-meta:{}-->",
            B64.encode(self.meta_json().to_string())
        ));
        for block in &self.blocks {
            out.push_str(SEP);
            out.push_str(&block.html(false));
        }
        out
    }
    pub fn html(&self) -> String {
        self.encode(false)
    }
    pub fn safe_html(&self) -> String {
        self.encode(true)
    }
    fn insert(&mut self, block: Block) {
        let index = self.active + 1;
        if let Block::Text(t) = &mut self.blocks[self.active] {
            if let Some(after) = t.split() {
                self.blocks.insert(index, Block::Text(after))
            }
        }
        if matches!(block, Block::Task(..)) {
            self.focus = Some(index)
        }
        self.blocks.insert(index, block);
        if !matches!(self.blocks.last(), Some(Block::Text(_))) {
            self.blocks.push(Block::Text(Text::new("")))
        }
        self.active = index;
        if matches!(self.blocks[index],Block::PageBreak|Block::SectionBreak(_)) {
            if let Some(Block::Text(t))=self.blocks.get_mut(index+1) {
                t.select_range(0..0);
                self.active=index+1;
                self.focus=Some(index+1);
            }
        }
    }
    fn insert_path(&mut self, path: &Path) -> Result<bool> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        ensure!(
            matches!(ext.as_str(), "jpg" | "jpeg" | "png"),
            "Solo se admiten imágenes PNG o JPEG."
        );
        ensure!(
            path.metadata()?.len() < 32_000_000,
            "El archivo supera 32 MB"
        );
        ensure!(
            self.blocks
                .iter()
                .filter(|b| matches!(b, Block::Picture { .. }))
                .count()
                < 24,
            "Máximo 24 imágenes por documento"
        );
        let block = Block::image(&std::fs::read(path)?)?;
        ensure!(
            self.html().len() + block.html(false).len() + 128 < 16_000_000,
            "La imagen haría que el documento superase 16 MB"
        );
        self.insert(block);
        Ok(true)
    }
    fn pick(&mut self) -> Result<bool> {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Imágenes", &["jpg", "jpeg", "png"])
            .pick_file()
        else {
            return Ok(false);
        };
        self.insert_path(&path)
    }
    /// Geometría de la página A4 según el ancho disponible y el zoom:
    /// (ancho de página, alto de página, ancho útil, alto útil sin pie).
    fn page_geometry(&self, available: f32) -> (f32, f32, f32, f32) {
        self.page_geometry_setup(&self.setup, available)
    }
    fn page_geometry_setup(
        &self,
        setup: &PageSetup,
        available: f32,
    ) -> (f32, f32, f32, f32) {
        let (width_mm, height_mm) = setup.dimensions_mm();
        let natural_w = width_mm * 96. / 25.4;
        let page_w = (available - 12.).clamp(180., natural_w * self.zoom);
        let scale = page_w / natural_w;
        let page_h = height_mm * 96. / 25.4 * scale;
        let margin = setup.margin_mm * 96. / 25.4 * scale;
        (
            page_w,
            page_h,
            (page_w - 2. * margin).max(100.),
            (page_h - 2. * margin - 52.).max(120.),
        )
    }
    fn block_height(&mut self, ui: &Ui, index: usize, content_w: f32) -> f32 {
        let active = self.active;
        let heading_count = self.headings().len();
        let reference_count = self.references.len();
        match &mut self.blocks[index] {
            Block::Text(text) => text.height(ui, content_w) + 6.,
            Block::Task(..) => 34.,
            Block::PageBreak | Block::SectionBreak(_) => 30.,
            Block::Toc => 40. + heading_count as f32 * 24.,
            Block::Bibliography => 40. + reference_count as f32 * 28.,
            Block::Table(rows) => {
                rows.len() as f32 * 31. + if active == index { 38. } else { 6. }
            }
            Block::Picture {
                width,
                y,
                caption,
                crop,
                texture,
                ..
            } => {
                let display_w = (*width as f32).min(content_w);
                let display_h = match texture {
                    Some(tex) => {
                        let size = tex.size_vec2();
                        display_w * size.y / size.x.max(1.)
                    }
                    None => display_w * 0.62,
                } * (1. - (crop[1] + crop[3]) / 100.).max(0.1);
                display_h
                    + 14.
                    + y.max(0.)
                    + if caption.is_empty() { 0. } else { 24. }
                    + if active == index { 76. } else { 0. }
            }
        }
    }
    /// Reparte los bloques en páginas A4. Un salto manual cierra la página.
    fn paginate(
        &mut self,
        ui: &Ui,
        available: f32,
    ) -> (Vec<Vec<usize>>, Vec<f32>, Vec<PageSetup>) {
        let mut pages: Vec<Vec<usize>> = vec![Vec::new()];
        let mut setups = vec![self.setup.clone()];
        let mut heights = vec![0.; self.blocks.len()];
        let mut used = 0.;
        for i in 0..self.blocks.len() {
            let setup = setups.last().unwrap().clone();
            let (_, _, content_w, content_h) = self.page_geometry_setup(&setup, available);
            let height = self.block_height(ui, i, content_w);
            heights[i] = height;
            match &self.blocks[i] {
                Block::PageBreak => {
                    pages.last_mut().unwrap().push(i);
                    pages.push(Vec::new());
                    setups.push(setup);
                    used = 0.;
                    continue;
                }
                Block::SectionBreak(next) => {
                    pages.last_mut().unwrap().push(i);
                    pages.push(Vec::new());
                    setups.push(next.clone());
                    used = 0.;
                    continue;
                }
                _ => {}
            }
            if used > 0. && used + height > content_h {
                pages.push(Vec::new());
                setups.push(setup);
                used = 0.;
            }
            pages.last_mut().unwrap().push(i);
            used += height;
        }
        if pages.len() > 1 && pages.last().is_some_and(|page| page.is_empty()) {
            pages.pop();
            setups.pop();
        }
        (pages, heights, setups)
    }
    fn reflow(&mut self,ui:&Ui,available:f32) {
        let mut setup=self.setup.clone();
        let (_,_,mut width,mut height)=self.page_geometry(available);
        let mut remaining=height;
        let mut index=0;
        let mut splits=0;
        while index<self.blocks.len() {
            if let Block::SectionBreak(next)=&self.blocks[index] {setup=next.clone();}
            if matches!(self.blocks[index],Block::PageBreak|Block::SectionBreak(_)) {
                (_,_,width,height)=self.page_geometry_setup(&setup,available);
                remaining=height;
                index+=1;
                continue;
            }
            let h=self.block_height(ui,index,width);
            if h<=remaining {remaining-=h;index+=1;continue;}
            if let Block::Text(t)=&mut self.blocks[index] {
                let fit=if remaining>=60. {t.fit_rows(ui,width,remaining-6.)} else {None};
                if let Some(at)=fit {
                    let follow=t.focused(ui) || self.focus==Some(index);
                    let tail_selected=t.selection().start>=at;
                    if let Some(tail)=t.split_at(at) {
                        self.blocks.insert(index+1,Block::Text(tail));
                        if self.active>index || (self.active==index && tail_selected) {self.active+=1;}
                        if let Some(i)=&mut self.focus {if *i>index {*i+=1;}}
                        if follow {self.focus=Some(index+usize::from(tail_selected));}
                        if let Some((i,_))=&mut self.removed {if *i>index {*i+=1;}}
                        splits+=1;
                        if splits>=64 {ui.ctx().request_repaint();break;}
                        remaining=height;
                        index+=1;
                        continue;
                    }
                }
                if remaining<height && h>height {remaining=height;continue;}
            }
            remaining=(height-h).max(0.);
            index+=1;
        }
    }

    fn navigate_pages(&mut self,ui:&Ui,pages:&[Vec<usize>],setups:&[PageSetup],available:f32){
        let Some(Block::Text(t))=self.blocks.get(self.active) else {return;};
        if !t.focused(ui) || !t.selection().is_empty(){return;}
        use egui::Key;
        let Some(key)=ui.input(|i|[Key::PageDown,Key::PageUp,Key::ArrowDown,Key::ArrowUp,Key::ArrowRight,Key::ArrowLeft]
            .into_iter().find(|k|i.modifiers.is_none() && i.key_pressed(*k))) else {return;};
        let down=matches!(key,Key::PageDown|Key::ArrowDown|Key::ArrowRight);
        let Some(page)=pages.iter().position(|p|p.contains(&self.active)) else {return;};
        let jump=matches!(key,Key::PageUp|Key::PageDown);
        let width=self.page_geometry_setup(&setups[page],available).2;
        if !jump {
            let at_edge=match key {
                Key::ArrowLeft=>t.selection().start==0,
                Key::ArrowRight=>t.selection().end==t.char_count(),
                _=>t.edge(ui,width,down)
            };
            if !at_edge {return;}
        }
        let is_text=|i:&usize|matches!(self.blocks[*i],Block::Text(_));
        let target=if jump {
            let destination=if down {page+1} else {page.wrapping_sub(1)};
            pages.get(destination).and_then(|p|p.iter().copied().find(is_text))
        } else if down { (self.active+1..self.blocks.len()).find(is_text) }
        else { (0..self.active).rev().find(is_text) };
        if let Some(i)=target {
            if let Block::Text(next)=&mut self.blocks[i] {
                if !ui.input_mut(|input|input.consume_key(egui::Modifiers::NONE,key)){return;}
                let at=if down || jump {0} else {next.char_count()};
                next.select_range(at..at);
                self.active=i;
                self.focus=Some(i);
            }
        }
    }
    /// Errores ortográficos únicos del documento, en orden de aparición.
    fn spell_errors(&mut self) -> Vec<String> {
        if !self.spell_on {
            return Vec::new();
        }
        let mut seen = BTreeSet::new();
        let mut errors = Vec::new();
        for block in &mut self.blocks {
            if let Block::Text(text) = block {
                let ignored: BTreeSet<String> =
                    self.ignored.union(&self.personal).cloned().collect();
                for (_, word) in text.misspellings(self.lang, &ignored) {
                    if seen.insert(word.clone()) {
                        errors.push(word.clone());
                    }
                }
            }
        }
        errors
    }
    fn spell_suggestions(&mut self, word: &str) -> Vec<String> {
        self.suggestions
            .entry((self.lang, word.to_string()))
            .or_insert_with(|| crate::spell::suggest(self.lang, word, 5))
            .clone()
    }
    fn grammar_issues(&self) -> Vec<String> {
        let text = self.text();
        let mut issues = Vec::new();
        if text.contains("  ") {
            issues.push("Doble espacio".into());
        }
        for mark in [" .", " ,", " ;", " :", " !", " ?"] {
            if text.contains(mark) {
                issues.push(format!("Espacio antes de «{}»", mark.trim()));
            }
        }
        let words: Vec<String> = text
            .split(|c: char| !c.is_alphabetic())
            .filter(|word| !word.is_empty())
            .map(|word| word.to_lowercase())
            .collect();
        for pair in words.windows(2) {
            if pair[0] == pair[1] && pair[0].chars().count() > 2 {
                issues.push(format!("Palabra repetida: «{}»", pair[0]));
                break;
            }
        }
        let mut sentence_start = true;
        for ch in text.chars() {
            if sentence_start && ch.is_alphabetic() {
                if ch.is_lowercase() {
                    issues.push("Frase que empieza en minúscula".into());
                    break;
                }
                sentence_start = false;
            } else if matches!(ch, '.' | '!' | '?') {
                sentence_start = true;
            }
        }
        for (open, close, name) in [('(', ')', "paréntesis"), ('[', ']', "corchetes")] {
            if text.matches(open).count() != text.matches(close).count() {
                issues.push(format!("{name} sin cerrar"));
            }
        }
        if text.matches('"').count() % 2 == 1 {
            issues.push("Comillas sin cerrar".into());
        }
        issues
    }

    fn panels(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        // Buscar y reemplazar
        if self.search_open {
            let mut open = true;
            egui::Window::new("Buscar y reemplazar")
                .open(&mut open)
                .default_width(420.)
                .show(ui.ctx(), |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Buscar");
                        ui.add(TextEdit::singleline(&mut self.find_text).desired_width(240.));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Reemplazar");
                        ui.add(
                            TextEdit::singleline(&mut self.replace_text).desired_width(240.),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut self.find_case, "Mayúsculas");
                        ui.checkbox(&mut self.find_whole, "Palabra completa");
                        ui.checkbox(&mut self.find_regex, "Regex");
                    });
                    let mut matches: Vec<(usize, std::ops::Range<usize>)> = Vec::new();
                    let mut error = String::new();
                    for (index, block) in self.blocks.iter().enumerate() {
                        if let Block::Text(text) = block {
                            match text.find_ranges(
                                &self.find_text,
                                self.find_case,
                                self.find_whole,
                                self.find_regex,
                            ) {
                                Ok(ranges) => {
                                    matches.extend(ranges.into_iter().map(|range| (index, range)))
                                }
                                Err(message) => error = message,
                            }
                        }
                    }
                    if !error.is_empty() {
                        ui.colored_label(egui::Color32::from_rgb(195, 64, 48), error);
                    } else {
                        ui.label(format!("{} coincidencias en el texto", matches.len()));
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Anterior").clicked() && !matches.is_empty() {
                            self.find_index = self
                                .find_index
                                .checked_sub(1)
                                .unwrap_or(matches.len() - 1);
                            let (block, range) = matches[self.find_index % matches.len()].clone();
                            self.active = block;
                            if let Block::Text(text) = &mut self.blocks[block] {
                                text.select_range(range);
                            }
                            self.focus = Some(block);
                        }
                        if ui.button("Siguiente").clicked() && !matches.is_empty() {
                            self.find_index = (self.find_index + 1) % matches.len();
                            let (block, range) = matches[self.find_index].clone();
                            self.active = block;
                            if let Block::Text(text) = &mut self.blocks[block] {
                                text.select_range(range);
                            }
                            self.focus = Some(block);
                        }
                        if ui.button("Reemplazar").clicked() && !matches.is_empty() {
                            let (block, range) =
                                matches[self.find_index.min(matches.len() - 1)].clone();
                            if let Block::Text(text) = &mut self.blocks[block] {
                                changed |= text.replace_range(range, &self.replace_text.clone());
                            }
                        }
                        if ui.button("Reemplazar todo").clicked() {
                            let mut by_block: std::collections::BTreeMap<
                                usize,
                                Vec<std::ops::Range<usize>>,
                            > = Default::default();
                            for (block, range) in matches {
                                by_block.entry(block).or_default().push(range);
                            }
                            for (block, ranges) in by_block {
                                if let Block::Text(text) = &mut self.blocks[block] {
                                    changed |= text.replace_ranges(
                                        &ranges,
                                        &self.replace_text.clone(),
                                    ) > 0;
                                }
                            }
                            // Tareas y tablas: sustitución literal sencilla.
                            if !self.find_regex && !self.find_text.is_empty() {
                                let needle = if self.find_case {
                                    self.find_text.clone()
                                } else {
                                    self.find_text.to_lowercase()
                                };
                                for block in &mut self.blocks {
                                    match block {
                                        Block::Task(_, line) => {
                                            if line.to_lowercase().contains(&needle) {
                                                *line = line.replace(
                                                    &self.find_text.clone(),
                                                    &self.replace_text.clone(),
                                                );
                                                changed = true;
                                            }
                                        }
                                        Block::Table(rows) => {
                                            for row in rows {
                                                for cell in row {
                                                    if cell.text.to_lowercase().contains(&needle) {
                                                        cell.text = cell.text.replace(
                                                            &self.find_text.clone(),
                                                            &self.replace_text.clone(),
                                                        );
                                                        changed = true;
                                                    }
                                                }
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                    });
                });
            self.search_open = open;
        }
        // Esquema, enlaces, marcadores y notas
        if self.outline_open {
            let mut open = true;
            egui::Window::new("Esquema, enlaces y notas")
                .open(&mut open)
                .default_width(420.)
                .show(ui.ctx(), |ui| {
                    let headings = self.headings();
                    if headings.is_empty() {
                        ui.label("Sin encabezados. Aplica Encabezado 1–6 a los títulos.");
                    }
                    for (block, level, title, pos) in headings {
                        if ui
                            .button(format!(
                                "{}{}",
                                "  ".repeat(level.saturating_sub(1) as usize),
                                title
                            ))
                            .clicked()
                        {
                            self.active = block;
                            if let Block::Text(text) = &mut self.blocks[block] {
                                text.select_range(pos..pos);
                            }
                            self.focus = Some(block);
                        }
                    }
                    ui.separator();
                    ui.label("Aplica sobre el texto seleccionado:");
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.link_text)
                                .hint_text("https://… o #marcador")
                                .desired_width(230.),
                        );
                        if ui.button("Enlace").clicked() {
                            if let Block::Text(text) = &mut self.blocks[self.active] {
                                changed |= text.apply_link(&self.link_text.clone());
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.bookmark_text)
                                .hint_text("nombre-del-marcador")
                                .desired_width(230.),
                        );
                        if ui.button("Marcador").clicked() {
                            if let Block::Text(text) = &mut self.blocks[self.active] {
                                changed |= text.apply_bookmark(&self.bookmark_text.clone());
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.footnote_text)
                                .hint_text("Texto de la nota al pie")
                                .desired_width(230.),
                        );
                        if ui.button("Nota al pie").clicked() {
                            if let Block::Text(text) = &mut self.blocks[self.active] {
                                changed |= text.apply_footnote(&self.footnote_text.clone());
                            }
                        }
                    });
                });
            self.outline_open = open;
        }
        // Página y secciones
        if self.page_open {
            let mut open = true;
            egui::Window::new("Página, encabezado y pie")
                .open(&mut open)
                .default_width(460.)
                .show(ui.ctx(), |ui| {
                    let editing_section = matches!(
                        self.blocks.get(self.active),
                        Some(Block::SectionBreak(_))
                    );
                    ui.label(if editing_section {
                        "Editando la sección seleccionada"
                    } else {
                        "Editando la página del documento"
                    });
                    let setup = match &mut self.blocks[self.active] {
                        Block::SectionBreak(setup) => setup,
                        _ => &mut self.setup,
                    };
                    ui.horizontal_wrapped(|ui| {
                        for size in ["A4", "A5", "Carta", "Oficio"] {
                            if ui
                                .selectable_value(&mut setup.size, size.to_owned(), size)
                                .clicked()
                            {
                                changed = true;
                            }
                        }
                        if ui.checkbox(&mut setup.landscape, "Horizontal").changed() {
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Márgenes (mm)");
                        if ui
                            .add(egui::Slider::new(&mut setup.margin_mm, 5.0..=60.0))
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    ui.label("Encabezado");
                    if ui
                        .add(TextEdit::singleline(&mut setup.header).desired_width(380.))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label("Pie");
                    if ui
                        .add(TextEdit::singleline(&mut setup.footer).desired_width(380.))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.small("Marcas: {page} {pages} {title} {date}");
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Numeración desde");
                        if ui
                            .add(egui::DragValue::new(&mut setup.number_start).range(0..=10000))
                            .changed()
                        {
                            changed = true;
                        }
                        for (value, label) in
                            [("arabic", "1, 2, 3"), ("roman", "i, ii, iii"), ("alpha", "a, b, c")]
                        {
                            if ui
                                .selectable_value(
                                    &mut setup.number_format,
                                    value.to_owned(),
                                    label,
                                )
                                .clicked()
                            {
                                changed = true;
                            }
                        }
                    });
                    if !editing_section {
                        self.margin =
                            (self.setup.margin_mm * 96. / 25.4).round().clamp(18., 120.) as i8;
                    }
                });
            self.page_open = open;
        }
        // Comentarios y control de cambios
        if self.comments_open {
            let mut open = true;
            egui::Window::new("Comentarios y cambios")
                .open(&mut open)
                .default_width(480.)
                .show(ui.ctx(), |ui| {
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.comment_author)
                                .hint_text("Tu nombre")
                                .desired_width(130.),
                        );
                        ui.add(
                            TextEdit::singleline(&mut self.comment_text)
                                .hint_text("Comentario sobre la selección")
                                .desired_width(230.),
                        );
                        if ui.button("Comentar").clicked() {
                            if let Block::Text(text) = &mut self.blocks[self.active] {
                                let quote = text.selected_text();
                                if !quote.is_empty() && !self.comment_text.trim().is_empty() {
                                    let id = format!(
                                        "c{}-{}",
                                        chrono::Utc::now().timestamp_millis(),
                                        self.comments.len()
                                    );
                                    if text.apply_comment(&id) {
                                        self.comments.push(DocComment {
                                            id,
                                            author: if self.comment_author.trim().is_empty() {
                                                "Hugo".into()
                                            } else {
                                                self.comment_author.trim().into()
                                            },
                                            text: self.comment_text.trim().into(),
                                            quote,
                                            resolved: false,
                                            replies: Vec::new(),
                                        });
                                        self.comment_text.clear();
                                        changed = true;
                                    }
                                }
                            }
                        }
                    });
                    egui::ScrollArea::vertical()
                        .id_salt("comentarios_doc")
                        .max_height(300.)
                        .show(ui, |ui| {
                            let mut delete = None;
                            for (index, comment) in self.comments.iter_mut().enumerate() {
                                ui.separator();
                                ui.label(format!(
                                    "{} · «{}»{}",
                                    comment.author,
                                    comment.quote.chars().take(80).collect::<String>(),
                                    if comment.resolved { " · resuelto" } else { "" }
                                ));
                                ui.label(&comment.text);
                                for reply in &comment.replies {
                                    ui.small(format!("↳ {reply}"));
                                }
                                ui.horizontal(|ui| {
                                    if ui
                                        .small_button(if comment.resolved {
                                            "Reabrir"
                                        } else {
                                            "Resolver"
                                        })
                                        .clicked()
                                    {
                                        comment.resolved = !comment.resolved;
                                        changed = true;
                                    }
                                    if ui.small_button("Responder").clicked()
                                        && !self.comment_text.trim().is_empty()
                                    {
                                        comment.replies.push(format!(
                                            "{}: {}",
                                            if self.comment_author.trim().is_empty() {
                                                "Hugo"
                                            } else {
                                                self.comment_author.trim()
                                            },
                                            self.comment_text.trim()
                                        ));
                                        self.comment_text.clear();
                                        changed = true;
                                    }
                                    if ui.small_button("Borrar").clicked() {
                                        delete = Some(index);
                                    }
                                });
                            }
                            if let Some(index) = delete {
                                let removed = self.comments.remove(index);
                                for block in &mut self.blocks {
                                    if let Block::Text(text) = block {
                                        text.remove_comment(&removed.id);
                                    }
                                }
                                changed = true;
                            }
                        });
                    ui.separator();
                    if ui
                        .checkbox(&mut self.track_changes, "Control de cambios")
                        .changed()
                    {
                        for block in &mut self.blocks {
                            if let Block::Text(text) = block {
                                text.set_track_changes(self.track_changes);
                            }
                        }
                        changed = true;
                    }
                    let (insertions, deletions) = self
                        .blocks
                        .iter()
                        .filter_map(|block| match block {
                            Block::Text(text) => Some(text.tracked_counts()),
                            _ => None,
                        })
                        .fold((0, 0), |(a, b), (c, d)| (a + c, b + d));
                    ui.label(format!(
                        "{insertions} caracteres insertados · {deletions} borrados"
                    ));
                    ui.horizontal(|ui| {
                        if ui.button("Aceptar todos").clicked() {
                            for block in &mut self.blocks {
                                if let Block::Text(text) = block {
                                    changed |= text.resolve_changes(true);
                                }
                            }
                        }
                        if ui.button("Rechazar todos").clicked() {
                            for block in &mut self.blocks {
                                if let Block::Text(text) = block {
                                    changed |= text.resolve_changes(false);
                                }
                            }
                        }
                    });
                });
            self.comments_open = open;
        }
        // Referencias
        if self.references_open {
            let mut open = true;
            egui::Window::new("Referencias y citas")
                .open(&mut open)
                .default_width(480.)
                .show(ui.ctx(), |ui| {
                    for (label, value) in [
                        ("Clave", &mut self.reference_key),
                        ("Autor", &mut self.reference_author),
                        ("Título", &mut self.reference_title),
                        ("Año", &mut self.reference_year),
                        ("Fuente/URL", &mut self.reference_source),
                    ] {
                        ui.horizontal(|ui| {
                            ui.label(label);
                            ui.add(TextEdit::singleline(value).desired_width(300.));
                        });
                    }
                    if ui.button("Añadir referencia").clicked()
                        && !self.reference_key.trim().is_empty()
                    {
                        self.references.push(Reference {
                            key: self.reference_key.trim().into(),
                            author: self.reference_author.trim().into(),
                            title: self.reference_title.trim().into(),
                            year: self.reference_year.trim().into(),
                            source: self.reference_source.trim().into(),
                        });
                        changed = true;
                    }
                    ui.separator();
                    let mut delete = None;
                    for (index, reference) in self.references.iter().enumerate() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!(
                                "[{}] {} ({}) {}",
                                reference.key, reference.author, reference.year, reference.title
                            ));
                            if ui.small_button("Citar").clicked() {
                                if let Block::Text(text) = &mut self.blocks[self.active] {
                                    text.insert_at_cursor(&format!(
                                        " ({}, {})",
                                        reference.author, reference.year
                                    ));
                                    changed = true;
                                }
                            }
                            if ui.small_button("Borrar").clicked() {
                                delete = Some(index);
                            }
                        });
                    }
                    if let Some(index) = delete {
                        self.references.remove(index);
                        changed = true;
                    }
                    if ui.button("Insertar bibliografía").clicked() {
                        self.insert(Block::Bibliography);
                        changed = true;
                    }
                });
            self.references_open = open;
        }
        changed
    }

    pub fn show(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        let down = ui.input(|i| i.pointer.any_down());
        if down && !self.pointer_down {
            self.gesture_recorded = false;
        }
        self.pointer_down = down;
        let before = self.blocks.clone();
        let mut jump_to = None;
        let mut undo_click = false;
        let mut redo_click = false;
        let dropping = ui.input(|i| !i.raw.hovered_files.is_empty());
        let dropped: Vec<_> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        for path in dropped {
            match self.insert_path(&path) {
                Ok(v) => changed |= v,
                Err(e) => self.warning = e.to_string(),
            }
        }
        let spell_errors = if self.spell_on {
            self.spell_errors().len()
        } else {
            0
        };
        egui::Frame::new()
            .fill(look::panel())
            .inner_margin(6)
            .corner_radius(8)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().interact_size.y = 26.;
                    ui.menu_button(RichText::new("Insertar").strong().color(look::accent()), |ui| {
                        ui.set_min_width(175.);
                    if ui
                        .button("Texto")
                        .on_hover_text("Nuevo bloque de texto")
                        .clicked()
                    {
                        self.insert(Block::Text(Text::new("")));
                        changed = true; ui.close_menu();
                    }
                    ui.menu_button("Tabla", |ui| {
                        ui.label("Filas y columnas");
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::DragValue::new(&mut self.rows)
                                    .range(1..=50)
                                    .suffix(" filas"),
                            );
                            ui.add(
                                egui::DragValue::new(&mut self.cols)
                                    .range(1..=10)
                                    .suffix(" columnas"),
                            );
                        });
                        if ui.button("Insertar tabla").clicked() {
                            self.insert(Block::Table(vec![
                                vec![Cell::new(""); self.cols];
                                self.rows
                            ]));
                            changed = true;
                            ui.close_menu()
                        }
                    });
                    if ui
                        .button("Imagen")
                        .on_hover_text("Insertar PNG o JPEG desde el equipo")
                        .clicked()
                    {
                        ui.close_menu(); self.warning.clear();
                        match self.pick() {
                            Ok(v) => changed |= v,
                            Err(e) => self.warning = e.to_string(),
                        }
                    }
                    if ui
                        .button("Lista de tareas")
                        .on_hover_text("Pulsa Intro para añadir otra tarea")
                        .clicked()
                    {
                        self.insert(Block::Task(false, String::new()));
                        changed = true; ui.close_menu();
                    }
                    if ui
                        .button("Salto de página")
                        .on_hover_text("Lo siguiente empieza en una página nueva")
                        .clicked()
                    {
                        self.insert(Block::PageBreak);
                        changed = true; ui.close_menu();
                    }
                    if ui.button("Índice").clicked() {
                        self.insert(Block::Toc);
                        changed = true; ui.close_menu();
                    }
                    if ui.button("Bibliografía").clicked() {
                        self.insert(Block::Bibliography);
                        changed = true; ui.close_menu();
                    }
                    if ui.button("Sección").on_hover_text("Nueva sección con su propia página").clicked() {
                        self.insert(Block::SectionBreak(self.setup.clone()));
                        changed = true; ui.close_menu();
                    }
                    });
                    ui.menu_button("Herramientas", |ui| {
                        ui.set_min_width(190.);

                    if ui.selectable_label(self.search_open, "Buscar").clicked() {
                        self.search_open = !self.search_open; ui.close_menu();
                    }
                    if ui.selectable_label(self.outline_open, "Esquema").clicked() {
                        self.outline_open = !self.outline_open; ui.close_menu();
                    }
                    if ui.selectable_label(self.page_open, "Página").clicked() {
                        self.page_open = !self.page_open; ui.close_menu();
                    }
                    if ui
                        .selectable_label(
                            self.comments_open,
                            format!("Comentarios ({})", self.comments.iter().filter(|c| !c.resolved).count()),
                        )
                        .clicked()
                    {
                        self.comments_open = !self.comments_open; ui.close_menu();
                    }
                    if ui.selectable_label(self.references_open, "Referencias").clicked() {
                        self.references_open = !self.references_open; ui.close_menu();
                    }

                    let spell_label = if !self.spell_on {
                        "Corrector: apagado".to_string()
                    } else if spell_errors > 0 {
                        format!("Corrector: {} · {spell_errors}", self.lang.name())
                    } else {
                        format!("Corrector: {} ✓", self.lang.name())
                    };
                    if ui
                        .selectable_label(self.spell_open, spell_label)
                        .on_hover_text("Idioma del corrector, errores y sugerencias")
                        .clicked()
                    {
                        self.spell_open = !self.spell_open; ui.close_menu();
                    }
                    ui.menu_button("Márgenes", |ui| {
                        for (m, label) in [(24, "Estrechos"), (56, "Normales"), (84, "Amplios")] {
                            if ui.selectable_value(&mut self.margin, m, label).clicked() {
                                self.setup.margin_mm = m as f32 * 25.4 / 96.;
                                changed = true;
                                ui.close_menu()
                            }
                        }
                    })
                    .response
                    .on_hover_text("Márgenes de la vista");
                    });
                    ui.separator();
                    if ui
                        .add_enabled(!self.undo.is_empty(), egui::Button::new("Deshacer"))
                        .on_hover_text("Retroceder al último cambio")
                        .clicked()
                    {
                        undo_click = true;
                    }
                    if ui
                        .add_enabled(!self.redo.is_empty(), egui::Button::new("Rehacer"))
                        .on_hover_text("Rehacer el último cambio deshecho")
                        .clicked()
                    {
                        redo_click = true;
                    }
                    if self.removed.is_some() && ui.button("Recuperar bloque").clicked() {
                        let (i, b) = self.removed.take().unwrap();
                        self.active = i.min(self.blocks.len());
                        self.blocks.insert(self.active, b);
                        changed = true
                    }
                    ui.separator();
                    ui.menu_button(format!("Zoom {} %", (self.zoom * 100.) as i32), |ui| {
                        for zoom in [0.75, 0.9, 1., 1.15] {
                            if ui
                                .selectable_value(
                                    &mut self.zoom,
                                    zoom,
                                    format!("{} %", (zoom * 100.) as i32),
                                )
                                .clicked()
                            {
                                ui.close_menu()
                            }
                        }
                    })
                    .response
                    .on_hover_text("Tamaño de la página en pantalla");
                    let shown = self.visible_page.min(self.page_count.saturating_sub(1));
                    ui.menu_button(format!("Página {} de {}", shown + 1, self.page_count), |ui| {
                        egui::ScrollArea::vertical().max_height(240.).show(ui, |ui| {
                            for n in 0..self.page_count {
                                if ui.selectable_label(n == shown, format!("Página {}", n + 1)).clicked() {
                                    jump_to = Some(n);
                                    ui.close_menu();
                                }
                            }
                        });
                    });
                    ui.menu_button(format!("{} palabras", self.words), |ui| {
                        ui.label(format!("{} caracteres", self.chars));
                        ui.label(format!("Lectura · {} min", self.words.div_ceil(200).max(1)));
                    });
                });
            });
        let mut history_action = false;
        if undo_click {
            self.undo_once();
            changed = true;
            history_action = true;
        } else if redo_click {
            self.redo_once();
            changed = true;
            history_action = true;
        }
        if !self.warning.is_empty() {
            ui.colored_label(look::accent(), &self.warning);
        }
        if let Block::Text(text) = &mut self.blocks[self.active] {
            changed |= text.controls(ui)
        } else {
            ui.horizontal_wrapped(|ui|{ui.small("Selecciona un texto para darle formato. Usa las flechas de cada elemento para moverlo.");});
        }
        if self.spell_open {
            let errors = self.spell_errors();
            let mut open = true;
            let mut replace: Option<(String, String)> = None;
            let mut ignore: Option<String> = None;
            let mut personal: Option<String> = None;
            let grammar = self.grammar_issues();
            egui::Window::new("Corrector ortográfico")
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .default_width(360.)
                .show(ui.ctx(), |ui| {
                    if ui
                        .checkbox(&mut self.spell_on, "Corrector activado")
                        .changed()
                    {
                        changed = true;
                    }
                    ui.add_space(4.);
                    ui.label(
                        RichText::new("IDIOMA DEL DOCUMENTO")
                            .small()
                            .strong()
                            .color(look::muted()),
                    );
                    ui.horizontal_wrapped(|ui| {
                        for lang in Lang::ALL {
                            if ui
                                .selectable_value(&mut self.lang, lang, lang.name())
                                .clicked()
                            {
                                self.spell_on = true;
                                changed = true;
                            }
                        }
                    });
                    ui.label(
                        RichText::new(
                            "El idioma se guarda con el documento. La corrección es local, sin conexión.",
                        )
                        .small()
                        .color(look::muted()),
                    );
                    ui.separator();
                    if !self.spell_on {
                        ui.label("El corrector está apagado para este documento.");
                    } else if errors.is_empty() {
                        ui.label("✓ Sin errores ortográficos.");
                    } else {
                        ui.label(format!(
                            "{} {} por revisar. Pulsa una sugerencia para corregir todas sus apariciones.",
                            errors.len(),
                            if errors.len() == 1 {
                                "palabra"
                            } else {
                                "palabras"
                            }
                        ));
                        egui::ScrollArea::vertical()
                            .id_salt("errores_ortografia")
                            .max_height(320.)
                            .show(ui, |ui| {
                                for word in errors.iter().take(60) {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new(word)
                                                .strong()
                                                .color(egui::Color32::from_rgb(205, 45, 45)),
                                        );
                                        for suggestion in self.spell_suggestions(word) {
                                            if ui.small_button(&suggestion).clicked() {
                                                replace =
                                                    Some((word.clone(), suggestion.clone()));
                                            }
                                        }
                                        if ui
                                            .small_button("Diccionario personal")
                                            .on_hover_text(
                                                "No volver a marcarla en ningún documento",
                                            )
                                            .clicked()
                                        {
                                            personal = Some(word.clone());
                                        }
                                        if ui
                                            .small_button("Ignorar")
                                            .on_hover_text(
                                                "No volver a marcarla en este documento",
                                            )
                                            .clicked()
                                        {
                                            ignore = Some(word.clone());
                                        }
                                    });
                                }
                                if errors.len() > 60 {
                                    ui.small(format!(
                                        "…y {} más. Corrige estas y aparecerán las siguientes.",
                                        errors.len() - 60
                                    ));
                                }
                            });
                    }
                    ui.separator();
                    ui.label(
                        RichText::new("GRAMÁTICA BÁSICA")
                            .small()
                            .strong()
                            .color(look::muted()),
                    );
                    if grammar.is_empty() {
                        ui.label("✓ Sin avisos básicos.");
                    } else {
                        for issue in &grammar {
                            ui.label(format!("• {issue}"));
                        }
                    }
                    if !self.ignored.is_empty() {
                        ui.separator();
                        ui.horizontal_wrapped(|ui| {
                            ui.small(format!(
                                "{} palabras ignoradas en este documento",
                                self.ignored.len()
                            ));
                            if ui.small_button("Dejar de ignorarlas").clicked() {
                                self.ignored.clear();
                                changed = true;
                            }
                        });
                    }
                });
            self.spell_open = open;
            if let Some((word, suggestion)) = replace {
                for block in &mut self.blocks {
                    if let Block::Text(text) = block {
                        text.replace_all(&word, &suggestion);
                    }
                }
                changed = true;
            }
            if let Some(word) = ignore {
                self.ignored.insert(word);
                changed = true;
            }
            if let Some(word) = personal {
                self.personal.insert(word.to_lowercase());
                self.pending_personal_word = Some(word);
            }
        }
        changed |= self.panels(ui);
        ui.add_space(6.);
        let mut action = None;
        // Páginas A4: se parte el texto que no cabe y cada hoja se dibuja
        // separada, con su número al pie, igual que saldrá al exportar.
        let available=ui.available_width();
        self.reflow(ui,available);
        let (pages, heights, setups) = self.paginate(ui, available);
        self.navigate_pages(ui,&pages,&setups,available);
        if let Some(page)=pages.iter().position(|p|p.contains(&self.active)) {
            if let Some(Block::Text(t))=self.blocks.get(self.active) {
                if t.focused(ui) && self.cursor_page.is_some_and(|(block,last)|block==self.active && last!=page) {
                    self.focus=Some(self.active);
                }
            }
            self.cursor_page=Some((self.active,page));
        }
        if self.page_count != pages.len() {
            self.page_count = pages.len();
            ui.ctx().request_repaint();
        }
        let count = self.blocks.len();
        let spell = self.spell_on.then(|| {
            (
                self.lang,
                self.ignored.union(&self.personal).cloned().collect(),
            )
        });
        egui::ScrollArea::vertical()
            .id_salt("doc-canvas")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    for (page_index, page) in pages.iter().enumerate() {
                        if page_index > 0 {
                            ui.add_space(18.);
                        }
                        let top = ui.cursor().top();
                        let guide = ui.clip_rect().top() + ui.clip_rect().height() * 0.35;
                        if page_index == 0 || top <= guide {
                            self.visible_page = page_index;
                        }
                        if jump_to == Some(page_index) {
                            ui.scroll_to_rect(egui::Rect::from_min_size(ui.cursor().min, vec2(1., 1.)), Some(egui::Align::Min));
                        }
                        let setup = &setups[page_index];
                        let (page_w, page_h, content_w, content_h) =
                            self.page_geometry_setup(setup, available);
                        let margin = ((page_w - content_w) / 2.).round() as i8;
                        let (header, footer) = setup.page_label(page_index, pages.len(), &self.document_title.clone());
                        let used: f32 = page.iter().map(|i| heights[*i]).sum();
                        egui::Frame::new()
                            .fill(look::panel())
                            .stroke(egui::Stroke::new(1., look::line()))
                            .corner_radius(4)
                            .inner_margin(margin)
                            .shadow(egui::Shadow {
                                offset: [0, 3],
                                blur: 14,
                                spread: 0,
                                color: egui::Color32::from_black_alpha(36),
                            })
                            .show(ui, |ui| {
                                ui.set_width(content_w);
                                ui.set_min_height(page_h - 2. * margin as f32);
                                ui.with_layout(
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.y = 6.;
                                        if !header.is_empty() {
                                            ui.vertical_centered(|ui| {
                                                ui.label(
                                                    RichText::new(&header)
                                                        .small()
                                                        .color(look::muted()),
                                                );
                                            });
                                            ui.separator();
                                        }
                                        for &i in page {
                                            ui.push_id(i, |ui| {
                                                let mut active = false;
                                                let tools = |ui: &mut Ui,
                                                             action: &mut Option<(
                                                    usize,
                                                    i32,
                                                )>| {
                                                    for (op, label, tip, enabled) in [
                                                        (-1, "↑", "Mover arriba", i > 0),
                                                        (
                                                            1,
                                                            "↓",
                                                            "Mover abajo",
                                                            i + 1 < count,
                                                        ),
                                                        (0, "×", "Quitar bloque", true),
                                                    ] {
                                                        if ui
                                                            .add_enabled(
                                                                enabled,
                                                                egui::Button::new(label).small(),
                                                            )
                                                            .on_hover_text(tip)
                                                            .clicked()
                                                        {
                                                            *action = Some((i, op))
                                                        }
                                                    }
                                                };
                                                let toc_headings = self.headings();
                                                let bibliography_refs =
                                                    self.references.clone();
                                                let block = &mut self.blocks[i];
                                                match block {
                                                    Block::Text(t) => {
                                                        if self.focus == Some(i) {
                                                            t.focus_at(ui);
                                                            self.focus = None;
                                                        }
                                                        changed |= t.body(
                                                            ui,
                                                            1,
                                                            spell.as_ref().map(|(lang, ignored)| {
                                                                (*lang, ignored)
                                                            }),
                                                        );
                                                        active = t.focused(ui);
                                                    }
                                                    Block::PageBreak => {
                                                        let selected = self.active == i;
                                                        ui.horizontal(|ui| {
                                                            let label = ui
                                                                .selectable_label(
                                                                    selected,
                                                                    "— Salto de página —",
                                                                )
                                                                .on_hover_text(
                                                                    "Lo siguiente empieza en una página nueva",
                                                                );
                                                            active |= label.clicked();
                                                            if selected {
                                                                tools(ui, &mut action);
                                                            }
                                                        });
                                                    }
                                                    Block::SectionBreak(setup) => {
                                                        let selected = self.active == i;
                                                        ui.horizontal_wrapped(|ui| {
                                                            let label = ui.selectable_label(
                                                                selected,
                                                                format!(
                                                                    "— Sección nueva · {} {} —",
                                                                    setup.size,
                                                                    if setup.landscape {
                                                                        "horizontal"
                                                                    } else {
                                                                        "vertical"
                                                                    }
                                                                ),
                                                            );
                                                            active |= label.clicked();
                                                            if selected {
                                                                if ui
                                                                    .small_button("Editar página")
                                                                    .clicked()
                                                                {
                                                                    self.page_open = true;
                                                                }
                                                                tools(ui, &mut action);
                                                            }
                                                        });
                                                    }
                                                    Block::Toc => {
                                                        let selected = self.active == i;
                                                        ui.vertical(|ui| {
                                                            ui.horizontal(|ui| {
                                                                ui.heading("Índice");
                                                                if selected {
                                                                    tools(ui, &mut action);
                                                                }
                                                            });
                                                            let headings = toc_headings.clone();
                                                            if headings.is_empty() {
                                                                ui.small("Añade encabezados y aparecerán aquí.");
                                                            }
                                                            for (_, level, title, _) in headings {
                                                                ui.label(format!(
                                                                    "{}{}",
                                                                    "    ".repeat(
                                                                        level.saturating_sub(1)
                                                                            as usize,
                                                                    ),
                                                                    title
                                                                ));
                                                            }
                                                        });
                                                        active |= ui
                                                            .interact(
                                                                ui.min_rect(),
                                                                ui.id().with("toc"),
                                                                egui::Sense::click(),
                                                            )
                                                            .clicked();
                                                    }
                                                    Block::Bibliography => {
                                                        let selected = self.active == i;
                                                        ui.vertical(|ui| {
                                                            ui.horizontal(|ui| {
                                                                ui.heading("Bibliografía");
                                                                if selected {
                                                                    tools(ui, &mut action);
                                                                }
                                                            });
                                                            if bibliography_refs.is_empty() {
                                                                ui.small("Añade referencias en el panel Referencias.");
                                                            }
                                                            let mut refs =
                                                                bibliography_refs.clone();
                                                            refs.sort_by(|a, b| {
                                                                a.author
                                                                    .to_lowercase()
                                                                    .cmp(&b.author.to_lowercase())
                                                            });
                                                            for reference in refs {
                                                                ui.label(format!(
                                                                    "{} ({}) {}. {}",
                                                                    reference.author,
                                                                    reference.year,
                                                                    reference.title,
                                                                    reference.source
                                                                ));
                                                            }
                                                        });
                                                        active |= ui
                                                            .interact(
                                                                ui.min_rect(),
                                                                ui.id().with("bibliografia"),
                                                                egui::Sense::click(),
                                                            )
                                                            .clicked();
                                                    }
                                                    Block::Task(done, line) => {
                                                        let selected = self.active == i;
                                                        ui.horizontal(|ui| {
                                                            let c = ui.checkbox(done, "");
                                                            changed |= c.changed();
                                                            active |= c.clicked();
                                                            let room = ui.available_width()
                                                                - if selected { 110. } else { 4. };
                                                            let edit = ui.add(
                                                                TextEdit::singleline(line)
                                                                    .desired_width(room.max(40.))
                                                                    .hint_text("Escribe una tarea")
                                                                    .text_color(if *done {
                                                                        look::muted()
                                                                    } else {
                                                                        look::ink()
                                                                    }),
                                                            );
                                                            if self.focus == Some(i) {
                                                                edit.request_focus();
                                                                edit.scroll_to_me(None);
                                                                self.focus = None;
                                                            }
                                                            active |=
                                                                edit.has_focus() || edit.clicked();
                                                            changed |= edit.changed();
                                                            if selected {
                                                                tools(ui, &mut action);
                                                            }
                                                            if edit.lost_focus()
                                                                && ui.input(|s| {
                                                                    s.key_pressed(egui::Key::Enter)
                                                                })
                                                            {
                                                                action = Some((i, 2))
                                                            }
                                                        });
                                                    }
                                                    Block::Table(rows) => {
                                                        let selected = self.active == i;
                                                        if selected {
                                                            ui.horizontal_wrapped(|ui| {
                                                                ui.small(format!(
                                                                    "Tabla   {} × {}",
                                                                    rows.len(),
                                                                    rows[0].len()
                                                                ));
                                                                if ui.small_button("+ Fila").clicked() {
                                                                    rows.push(vec![
                                                                        Cell::new("");
                                                                        rows[0].len()
                                                                    ]);
                                                                    changed = true;
                                                                }
                                                                if rows[0].len() < 12
                                                                    && ui
                                                                        .small_button("+ Columna")
                                                                        .clicked()
                                                                {
                                                                    for row in rows.iter_mut() {
                                                                        row.push(Cell::new(""))
                                                                    }
                                                                    changed = true;
                                                                }
                                                                if rows.len() > 1
                                                                    && rows
                                                                        .last()
                                                                        .unwrap()
                                                                        .iter()
                                                                        .all(|cell| cell.text.is_empty())
                                                                    && ui
                                                                        .small_button("− Fila")
                                                                        .clicked()
                                                                {
                                                                    rows.pop();
                                                                    changed = true;
                                                                }
                                                                if rows[0].len() > 1
                                                                    && rows.iter().all(|r| {
                                                                        r.last()
                                                                            .unwrap()
                                                                            .text
                                                                            .is_empty()
                                                                    })
                                                                    && ui
                                                                        .small_button("− Columna")
                                                                        .clicked()
                                                                {
                                                                    for r in rows.iter_mut() {
                                                                        r.pop();
                                                                    }
                                                                    changed = true;
                                                                }
                                                                if ui.small_button("Combinar →").clicked() {
                                                                    let (r, c) = self.active_cell;
                                                                    if r < rows.len()
                                                                        && c + 1 < rows[r].len()
                                                                        && !rows[r][c].hidden
                                                                    {
                                                                        let extra =
                                                                            rows[r][c + 1].text.clone();
                                                                        if !extra.is_empty() {
                                                                            rows[r][c]
                                                                                .text
                                                                                .push(' ');
                                                                            rows[r][c]
                                                                                .text
                                                                                .push_str(&extra);
                                                                        }
                                                                        rows[r][c].colspan +=
                                                                            rows[r][c + 1].colspan;
                                                                        rows[r][c + 1].hidden = true;
                                                                        rows[r][c + 1].text.clear();
                                                                        changed = true;
                                                                    }
                                                                }
                                                                if ui.small_button("Combinar ↓").clicked() {
                                                                    let (r, c) = self.active_cell;
                                                                    if r + 1 < rows.len()
                                                                        && c < rows[r].len()
                                                                        && !rows[r][c].hidden
                                                                    {
                                                                        let extra = rows[r + 1][c]
                                                                            .text
                                                                            .clone();
                                                                        if !extra.is_empty() {
                                                                            rows[r][c]
                                                                                .text
                                                                                .push(' ');
                                                                            rows[r][c]
                                                                                .text
                                                                                .push_str(&extra);
                                                                        }
                                                                        rows[r][c].rowspan +=
                                                                            rows[r + 1][c].rowspan;
                                                                        rows[r + 1][c].hidden = true;
                                                                        rows[r + 1][c].text.clear();
                                                                        changed = true;
                                                                    }
                                                                }
                                                                if ui.small_button("Separar").clicked() {
                                                                    let (r, c) = self.active_cell;
                                                                    if r < rows.len()
                                                                        && c < rows[r].len()
                                                                    {
                                                                        let (rowspan, colspan) = (
                                                                            rows[r][c].rowspan,
                                                                            rows[r][c].colspan,
                                                                        );
                                                                        for dr in 0..rowspan {
                                                                            for dc in 0..colspan {
                                                                                if r + dr < rows.len()
                                                                                    && c + dc
                                                                                        < rows[r].len()
                                                                                {
                                                                                    rows[r + dr][c + dc]
                                                                                        .hidden = false;
                                                                                }
                                                                            }
                                                                        }
                                                                        rows[r][c].rowspan = 1;
                                                                        rows[r][c].colspan = 1;
                                                                        changed = true;
                                                                    }
                                                                }
                                                                tools(ui, &mut action);
                                                            });
                                                        }
                                                        let w = ((ui.available_width() - 2.)
                                                            / rows[0].len() as f32
                                                            - 10.)
                                                            .max(44.);
                                                        egui::ScrollArea::horizontal()
                                                            .id_salt("cells")
                                                            .show(ui, |ui| {
                                                                ui.spacing_mut().item_spacing =
                                                                    egui::Vec2::ZERO;
                                                                for (r, row) in
                                                                    rows.iter_mut().enumerate()
                                                                {
                                                                    ui.horizontal(|ui| {
                                                                        for (c, cell) in
                                                                            row.iter_mut().enumerate()
                                                                        {
                                                                            if cell.hidden {
                                                                                ui.add_space(
                                                                                    w + 8.,
                                                                                );
                                                                                continue;
                                                                            }
                                                                            let cell_w = w
                                                                                * cell.colspan as f32
                                                                                + (cell.colspan - 1)
                                                                                    as f32
                                                                                    * 8.;
                                                                            egui::Frame::new()
                                                                                .fill(if r == 0 {
                                                                                    look::soft()
                                                                                } else {
                                                                                    look::panel()
                                                                                })
                                                                                .inner_margin(4)
                                                                                .stroke(
                                                                                    egui::Stroke::new(
                                                                                        1.,
                                                                                        look::line(),
                                                                                    ),
                                                                                )
                                                                                .show(ui, |ui| {
                                                                                    let edit = ui.add(
                                                                                        TextEdit::singleline(
                                                                                            &mut cell.text,
                                                                                        )
                                                                                        .frame(false)
                                                                                        .desired_width(cell_w),
                                                                                    );
                                                                                    changed |= edit.changed();
                                                                                    if edit.has_focus() {
                                                                                        active = true;
                                                                                        self.active_cell = (r, c);
                                                                                    }
                                                                                });
                                                                        }
                                                                    });
                                                                }
                                                            });
                                                    }
                                                    Block::Picture {
                                                        data,
                                                        width,
                                                        x,
                                                        y,
                                                        caption,
                                                        crop,
                                                        texture,
                                                        failed,
                                                    } => {
                                                        let selected = self.active == i;
                                                        if selected {
                                                            ui.horizontal_wrapped(|ui| {
                                                                ui.small(
                                                                    "Imagen · arrástrala para moverla",
                                                                );
                                                                ui.small("Ancho");
                                                                changed |= ui
                                                                    .add(
                                                                        egui::Slider::new(
                                                                            width, 60..=700,
                                                                        )
                                                                        .suffix(" px"),
                                                                    )
                                                                    .changed();
                                                                if (*x != 0. || *y != 0.)
                                                                    && ui
                                                                        .small_button(
                                                                            "Restablecer posición",
                                                                        )
                                                                        .clicked()
                                                                {
                                                                    *x = 0.;
                                                                    *y = 0.;
                                                                    changed = true;
                                                                }
                                                                tools(ui, &mut action);
                                                            });
                                                            ui.horizontal_wrapped(|ui| {
                                                                ui.small("Pie de foto");
                                                                changed |= ui
                                                                    .add(
                                                                        TextEdit::singleline(
                                                                            caption,
                                                                        )
                                                                        .desired_width(260.),
                                                                    )
                                                                    .changed();
                                                                for (index, label) in [
                                                                    "Recorte izq.",
                                                                    "arriba",
                                                                    "der.",
                                                                    "abajo",
                                                                ]
                                                                .iter()
                                                                .enumerate()
                                                                {
                                                                    ui.small(*label);
                                                                    changed |= ui
                                                                        .add(
                                                                            egui::DragValue::new(
                                                                                &mut crop[index],
                                                                            )
                                                                            .range(0.0..=45.0)
                                                                            .suffix(" %"),
                                                                        )
                                                                        .changed();
                                                                }
                                                            });
                                                        }
                                                        if texture.is_none() && !*failed {
                                                            let img = B64
                                                                .decode(
                                                                    data.split_once(',').unwrap().1,
                                                                )
                                                                .ok()
                                                                .and_then(|b| raster(&b).ok());
                                                            if let Some(img) = img {
                                                                let rgba = if img.width() > 1000
                                                                    || img.height() > 1000
                                                                {
                                                                    img.thumbnail(1000, 1000)
                                                                } else {
                                                                    img
                                                                }
                                                                .to_rgba8();
                                                                *texture = Some(ui.ctx().load_texture(
                                                                    "foto",
                                                                    egui::ColorImage::from_rgba_unmultiplied(
                                                                        [
                                                                            rgba.width() as usize,
                                                                            rgba.height() as usize,
                                                                        ],
                                                                        rgba.as_raw(),
                                                                    ),
                                                                    Default::default(),
                                                                ));
                                                            } else {
                                                                *failed = true
                                                            }
                                                        }
                                                        if let Some(tex) = texture {
                                                            let size = tex.size_vec2();
                                                            let avail = ui.available_width();
                                                            let factor = (*width as f32)
                                                                .min(avail)
                                                                / size.x.max(1.);
                                                            let mut display = size * factor;
                                                            display.x *= (1.
                                                                - (crop[0] + crop[2]) / 100.)
                                                                .max(0.1);
                                                            display.y *= (1.
                                                                - (crop[1] + crop[3]) / 100.)
                                                                .max(0.1);
                                                            let xmax = (avail - display.x).max(0.);
                                                            let ymin = -(display.y - 24.).max(0.);
                                                            let ymax = content_h;
                                                            *x = x.clamp(0., xmax);
                                                            *y = y.clamp(ymin, ymax);
                                                            let (slot, _) = ui
                                                                .allocate_exact_size(
                                                                    vec2(
                                                                        avail,
                                                                        display.y
                                                                            + 8.
                                                                            + (*y).max(0.),
                                                                    ),
                                                                    egui::Sense::hover(),
                                                                );
                                                            let rect = egui::Rect::from_min_size(
                                                                slot.min + vec2(*x, *y),
                                                                display,
                                                            );
                                                            let resp = ui.interact(
                                                                rect,
                                                                ui.id().with("imagen"),
                                                                egui::Sense::click_and_drag(),
                                                            );
                                                            if resp.dragged() {
                                                                let d = resp.drag_delta();
                                                                *x = (*x + d.x).clamp(0., xmax);
                                                                *y = (*y + d.y).clamp(ymin, ymax);
                                                                changed = true;
                                                            }
                                                            if resp.hovered() {
                                                                ui.ctx().set_cursor_icon(
                                                                    if resp.dragged() {
                                                                        egui::CursorIcon::Grabbing
                                                                    } else {
                                                                        egui::CursorIcon::Grab
                                                                    },
                                                                );
                                                            }
                                                            active |=
                                                                resp.clicked() || resp.dragged();
                                                            let p = ui.painter();
                                                            p.rect_filled(
                                                                rect.expand(2.),
                                                                3.,
                                                                look::panel(),
                                                            );
                                                            p.image(
                                                                tex.id(),
                                                                rect,
                                                                egui::Rect::from_min_max(
                                                                    egui::pos2(
                                                                        crop[0] / 100.,
                                                                        crop[1] / 100.,
                                                                    ),
                                                                    egui::pos2(
                                                                        1. - crop[2] / 100.,
                                                                        1. - crop[3] / 100.,
                                                                    ),
                                                                ),
                                                                egui::Color32::WHITE,
                                                            );
                                                            if !caption.is_empty() {
                                                                p.text(
                                                                    rect.center_bottom()
                                                                        + vec2(0., 12.),
                                                                    egui::Align2::CENTER_CENTER,
                                                                    caption.clone(),
                                                                    egui::FontId::proportional(
                                                                        13.,
                                                                    ),
                                                                    look::muted(),
                                                                );
                                                            }
                                                            if resp.hovered() || resp.dragged() {
                                                                p.rect_stroke(
                                                                    rect.expand(2.),
                                                                    3.,
                                                                    egui::Stroke::new(
                                                                        1.5_f32,
                                                                        look::accent(),
                                                                    ),
                                                                    egui::StrokeKind::Inside,
                                                                );
                                                            }
                                                            let _ = resp.on_hover_text(
                                                                "Arrastra para mover la imagen libremente por la página",
                                                            );
                                                        } else {
                                                            ui.small(
                                                                "No se pudo mostrar esta imagen.",
                                                            );
                                                        }
                                                    }
                                                }
                                                if active {
                                                    self.active = i
                                                }
                                            });
                                        }
                                        // Pie de página pegado al final de la hoja.
                                        ui.add_space((content_h - used).max(10.));
                                        if !footer.is_empty() {
                                            ui.vertical_centered(|ui| {
                                                ui.label(
                                                    RichText::new(&footer)
                                                        .small()
                                                        .color(look::muted()),
                                                );
                                            });
                                        }
                                    },
                                );
                            });
                    }
                    ui.add_space(24.);
                });
            });

        if let Some((i, op)) = action {
            match op {
                0 => {
                    self.removed = Some((i, self.blocks.remove(i)));
                    if self.blocks.is_empty() {
                        self.blocks.push(Block::Text(Text::new("")));
                    }
                    self.active = i.min(self.blocks.len() - 1)
                }
                2 => {
                    self.active = i;
                    self.insert(Block::Task(false, String::new()))
                }
                _ => {
                    let j = (i as isize + op as isize) as usize;
                    self.blocks.swap(i, j);
                    self.active = j
                }
            }
            changed = true;
        }
        if changed {
            if !history_action && !same_blocks(&before, &self.blocks) {
                let coalesce = down && self.gesture_recorded;
                if !coalesce {
                    self.remember(before);
                }
                self.gesture_recorded = true;
            }
            self.recount()
        }
        if dropping && ui.rect_contains_pointer(ui.max_rect()) {
            let rect = ui.max_rect().shrink(8.);
            let p = ui.painter();
            p.rect_filled(
                rect,
                12.,
                egui::Color32::from_rgba_unmultiplied(36, 92, 229, 42),
            );
            p.rect_stroke(
                rect,
                12.,
                egui::Stroke::new(2.0_f32, look::accent()),
                egui::StrokeKind::Inside,
            );
            p.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Suelta las imágenes PNG o JPEG para insertarlas",
                egui::FontId::proportional(17.),
                look::ink(),
            );
        }
        changed
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blocks_survive_save() {
        let mut doc = Editor::new("");
        doc.insert(Block::Task(true, "Pan & café <3".into()));
        doc.insert(Block::Table(vec![
            vec!["A".into(), "B".into()],
            vec!["1".into(), "dos & tres".into()],
        ]));
        let mut picture = Block::image(include_bytes!("../assets/brisa.png")).unwrap();
        if let Block::Picture { x, y, .. } = &mut picture {
            *x = 42.;
            *y = -18.;
        }
        doc.insert(picture);
        let html = doc.html();
        let saved = Editor::new(&html);
        assert_eq!(saved.text(), doc.text());
        assert_eq!(saved.html(), html);
        assert!(html.contains(r#"data-x="42" data-y="-18""#));
        assert!(saved.safe_html().contains("data:image/"));
        assert!(crate::pdf::rich(&saved.safe_html()).is_ok());
    }
    #[test]
    fn imagen_se_mueve_y_conserva_posicion() {
        let tmp = std::env::temp_dir().join(format!("brisa-img-{}.png", std::process::id()));
        std::fs::write(&tmp, include_bytes!("../assets/brisa.png")).unwrap();
        let mut doc = Editor::new("");
        assert!(doc.insert_path(&tmp).unwrap());
        std::fs::remove_file(&tmp).ok();
        let (mut x, mut y, width) = doc
            .blocks
            .iter()
            .find_map(|b| match b {
                Block::Picture { x, y, width, .. } => Some((*x, *y, *width)),
                _ => None,
            })
            .expect("falta la imagen");
        assert_eq!((x, y), (0., 0.));
        assert!((60..=540).contains(&width));
        x = 37.;
        y = 120.;
        doc.blocks
            .iter_mut()
            .find_map(|b| match b {
                Block::Picture { x: px, y: py, .. } => Some((px, py)),
                _ => None,
            })
            .map(|(px, py)| {
                *px = x;
                *py = y;
            })
            .expect("falta la imagen");
        let html = doc.html();
        assert!(html.contains(r#"data-x="37" data-y="120""#), "{html}");
        let mut saved = Editor::new(&html);
        let moved = saved.blocks.iter().find_map(|b| match b {
            Block::Picture { x, y, .. } => Some((*x, *y)),
            _ => None,
        });
        assert_eq!(moved, Some((37., 120.)));
        let before = saved.blocks.len();
        assert!(saved.insert_path(std::path::Path::new("no-existe.png")).is_err());
        assert_eq!(saved.blocks.len(), before);
    }
    #[test]
    fn deshacer_y_rehacer_bloques() {
        let mut doc = Editor::new("<p>Base</p>");
        let before = doc.blocks.clone();
        doc.insert(Block::Task(false, "Nueva tarea".into()));
        assert!(doc.text().contains("Nueva tarea"));
        doc.remember(before);
        doc.undo_once();
        assert!(!doc.text().contains("Nueva tarea"));
        assert!(doc.text().contains("Base"));
        doc.redo_once();
        assert!(doc.text().contains("Nueva tarea"));
    }
    #[test]
    fn paginacion_y_salto_manual() {
        let paragraph = "<p>Este es un párrafo de prueba con suficiente texto para ocupar varias líneas en la página y obligar al documento a repartirse entre hojas.</p>";
        let mut doc = Editor::new(&paragraph.repeat(60));
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                doc.reflow(ui,1000.);
                let (pages, _, _) = doc.paginate(ui, 1000.);
                assert!(pages.len() >= 3, "páginas: {}", pages.len());
                // Ningún bloque se pierde ni se repite al paginar.
                let placed: usize = pages.iter().map(Vec::len).sum();
                assert_eq!(placed, doc.blocks.len());
            });
        });
        assert!(doc.text().contains("párrafo de prueba"));
        // El salto manual se guarda y se recupera.
        doc.insert(Block::PageBreak);
        let html = doc.html();
        assert!(html.contains("page-break-after"), "{html}");
        let saved = Editor::new(&html);
        assert!(
            saved
                .blocks
                .iter()
                .any(|b| matches!(b, Block::PageBreak))
        );
        assert_eq!(saved.text(), doc.text());
    }
    #[test]
    fn idioma_del_corrector_se_guarda() {
        let mut doc = Editor::new("<p>Bon dia, gràcies</p>");
        doc.lang = Lang::Ca;
        doc.ignored.insert("Brisa".to_string());
        let html = doc.html();
        assert!(html.contains("lang=ca"), "{html}");
        let saved = Editor::new(&html);
        assert_eq!(saved.lang, Lang::Ca);
        assert!(saved.spell_on);
        assert!(saved.ignored.contains("Brisa"));
        assert_eq!(saved.text(), "Bon dia, gràcies");
        // La exportación no lleva los metadatos internos.
        assert!(!doc.safe_html().contains("brisa-lang"));
    }
    #[test]
    fn external_images_not_embedded() {
        let doc = Editor::new("<img src=\"https://example.org/a.jpg\"><p>ejemplo</p>");
        assert!(!doc.safe_html().contains("https://"));
        assert!(Block::image(b"garbage").is_err());
    }
}

#[test]
fn mixed_pages_keep_cursor_and_text(){
    let raw="á".repeat(4200);
    let mut doc=Editor::new("");
    let mut t=Text::new(&raw);
    t.select_range(4200..4200);
    doc.blocks=vec![Block::Text(Text::new("Título")),Block::SectionBreak(PageSetup{
        size:"A5".into(),landscape:true,..Default::default()
    }),Block::Text(t)];
    doc.active=2;
    doc.focus=Some(2);
    let ctx=egui::Context::default();
    let _=ctx.run(Default::default(),|ctx|{
        egui::CentralPanel::default().show(ctx,|ui|{
            doc.reflow(ui,900.);
            let (pages,heights,setups)=doc.paginate(ui,900.);
            assert!(pages.len()>2);
            for (p,setup) in pages.iter().zip(setups.iter()).skip(1) {
                let height=doc.page_geometry_setup(setup,900.).3;
                assert!(p.iter().map(|&i|heights[i]).sum::<f32>()<=height+0.1);
            }
            assert_eq!(doc.focus,Some(doc.blocks.len()-1));
            assert_eq!(doc.active,doc.blocks.len()-1);
            assert_eq!(doc.blocks[2..].iter().map(Block::plain).collect::<String>(),raw);
            let n=doc.blocks.len();
            doc.reflow(ui,900.);
            assert_eq!(doc.blocks.len(),n);
        });
    });
}

#[test]
fn page_keys_transfer_focus_both_ways() {
    let mut doc=Editor::new("");
    doc.blocks=vec![Block::Text(Text::new("Uno")),Block::PageBreak,Block::Text(Text::new("Dos"))];
    doc.focus=Some(0);
    let ctx=egui::Context::default();
    for (key,expected) in [(None,0),(Some(egui::Key::PageDown),2),(Some(egui::Key::PageUp),0)] {
        let mut input=egui::RawInput::default();
        input.screen_rect=Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1250.,720.)));
        if let Some(key)=key {
            input.events.push(egui::Event::Key{key,physical_key:None,pressed:true,repeat:false,modifiers:egui::Modifiers::NONE});
        }
        let _=ctx.run(input,|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                doc.show(ui);
                assert_eq!(doc.active,expected);
                assert!(matches!(&doc.blocks[expected],Block::Text(t) if t.focused(ui)));
            });
        });
    }
}
