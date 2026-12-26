use crate::look;
// Editor local. Los índices de estilos y selección cuentan caracteres Unicode.
use eframe::egui::{
    self, Color32, RichText, TextBuffer, TextEdit,
    text::{CCursor, CCursorRange, LayoutJob},
};
use regex::Regex;
use std::{
    cell::RefCell,
    collections::BTreeSet,
    hash::{Hash, Hasher},
    ops::Range,
    sync::atomic::{AtomicU64, Ordering},
};
const INK: Color32 = Color32::from_rgb(25, 37, 61);
const BLUE: Color32 = Color32::from_rgb(36, 92, 229);
const B: u8 = 1;
const I: u8 = 2;
const U: u8 = 4;
const S: u8 = 8;
const MARK: u8 = 16;
const SUB: u8 = 32;
const SUP: u8 = 64;
const STYLES: [(&str, u8); 7] = [
    ("Normal", 17),
    ("Encabezado 1", 32),
    ("Encabezado 2", 26),
    ("Encabezado 3", 22),
    ("Encabezado 4", 20),
    ("Encabezado 5", 18),
    ("Encabezado 6", 17),
];

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Alignment {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}
impl Alignment {
    fn css(self) -> &'static str {
        match self {
            Self::Left => "",
            Self::Center => r#" style="text-align:center""#,
            Self::Right => r#" style="text-align:right""#,
            Self::Justify => r#" style="text-align:justify""#,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Left => "Izquierda",
            Self::Center => "Centrado",
            Self::Right => "Derecha",
            Self::Justify => "Justificar",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Style {
    flags: u8,
    face: u8,
    heading: u8,
    spacing: u8,
    size: u8,
    color: Color32,
    link: u16,
    bookmark: u16,
    footnote: u16,
    comment: u16,
    change: u8, // 0 sin cambio · 1 inserción · 2 borrado
}
impl Default for Style {
    fn default() -> Self {
        Self {
            flags: 0,
            face: 0,
            heading: 0,
            spacing: 145,
            size: 17,
            color: INK,
            link: 0,
            bookmark: 0,
            footnote: 0,
            comment: 0,
            change: 0,
        }
    }
}
impl Style {
    fn has(self, flag: u8) -> bool {
        self.flags & flag != 0
    }
    fn family(self, registered: bool) -> egui::FontFamily {
        if !registered {
            return if self.face == 2 {
                egui::FontFamily::Monospace
            } else {
                egui::FontFamily::Proportional
            };
        }
        crate::fonts::family(self.face as usize, self.has(B))
    }
    fn css(&mut self, key: &str, v: &str) {
        match key {
            "color" if v.len() == 7 && v.starts_with('#') => {
                if let Ok(rgb) = u32::from_str_radix(&v[1..], 16) {
                    self.color = Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
                }
            }
            "font-family" | "face" => self.face = crate::fonts::find(v).min(255) as u8,
            "line-height" => {
                let ratio = if let Some(value) = v.strip_suffix('%') {
                    value.parse::<f32>().ok()
                } else {
                    v.parse::<f32>().ok().map(|n| 100. * n)
                };
                if let Some(n) = ratio.filter(|n| n.is_finite()) {
                    self.spacing = n.round().clamp(100., 250.) as u8;
                }
            }
            "font-weight" if matches!(v, "normal" | "400") => self.flags &= !B,
            "font-size" => {
                for (unit, factor) in [("pt", 4. / 3.), ("px", 1.)] {
                    if let Some(size) = v
                        .strip_suffix(unit)
                        .and_then(|s| s.trim().parse::<f32>().ok())
                        .filter(|n| n.is_finite())
                    {
                        self.size = (size * factor).round().clamp(9., 72.) as u8
                    }
                }
            }
            "font-weight" if matches!(v, "600" | "700" | "800" | "900" | "bold") => self.flags |= B,
            "font-style" if v == "italic" => self.flags |= I,
            "text-decoration" if v.contains("underline") => self.flags |= U,
            "background-color" if v != "" && v != "transparent" => self.flags |= MARK,
            _ => (),
        }
    }
    fn wrap(self, s: &str, page: &Page) -> String {
        let mut t = html_escape::encode_text(s).into_owned();
        for (f, tag) in [
            (B, "strong"),
            (I, "em"),
            (U, "u"),
            (S, "s"),
            (MARK, "mark"),
            (SUB, "sub"),
            (SUP, "sup"),
        ] {
            if self.has(f) {
                t = format!("<{tag}>{t}</{tag}>")
            }
        }
        let mut attr = String::new();
        if self.face != 0 {
            let face = crate::fonts::face(self.face as usize);
            attr.push_str(&format!(
                "font-family:{},{};",
                face.name, face.generic
            ));
        }
        if self.spacing != 145 {
            attr.push_str(&format!("line-height:{:.2};", self.spacing as f32 / 100.));
        }
        if self.heading != 0 && !self.has(B) {
            attr.push_str("font-weight:normal;");
        }
        if self.size != 17 || self.heading != 0 {
            attr.push_str(&format!("font-size:{}px;", self.size))
        }
        if self.color != INK {
            attr.push_str(&format!(
                "color:#{:02x}{:02x}{:02x};",
                self.color.r(),
                self.color.g(),
                self.color.b()
            ))
        }
        if !attr.is_empty() {
            t = format!(r#"<span style="{attr}">{t}</span>"#);
        }
        if self.comment != 0 {
            if let Some(id) = page.comments.get(self.comment as usize - 1) {
                t = format!(
                    r#"<span data-comment="{}">{t}</span>"#,
                    html_escape::encode_double_quoted_attribute(id)
                );
            }
        }
        if self.bookmark != 0 {
            if let Some(name) = page.bookmarks.get(self.bookmark as usize - 1) {
                t = format!(
                    r#"<a id="{}">{t}</a>"#,
                    html_escape::encode_double_quoted_attribute(name)
                );
            }
        }
        if self.link != 0 {
            if let Some(href) = page.links.get(self.link as usize - 1) {
                t = format!(
                    r#"<a href="{}">{t}</a>"#,
                    html_escape::encode_double_quoted_attribute(href)
                );
            }
        }
        if self.footnote != 0 {
            if let Some(note) = page.footnotes.get(self.footnote as usize - 1) {
                t = format!(
                    r#"<sup data-footnote="{}">{t}</sup>"#,
                    html_escape::encode_double_quoted_attribute(note)
                );
            }
        }
        match self.change {
            1 => format!("<ins>{t}</ins>"),
            2 => format!("<del>{t}</del>"),
            _ => t,
        }
    }
}

#[derive(Default, Clone)]
struct Page {
    text: String,
    styles: Vec<Style>,
    sel: Range<usize>,
    typing: Style,
    modified: bool,
    align: Alignment,
    links: Vec<String>,
    bookmarks: Vec<String>,
    footnotes: Vec<String>,
    comments: Vec<String>,
}
fn decode_html_attr(value: &str) -> String {
    html_escape::decode_html_entities(value).into_owned()
}

pub fn valid_link(value: &str) -> bool {
    let value = value.trim();
    value.starts_with('#')
        || value.starts_with("mailto:")
        || value.starts_with("https://")
        || value.starts_with("http://")
}

fn valid_anchor(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
}

impl Page {
    fn push(&mut self, s: &str, style: Style) {
        self.text.push_str(s);
        self.styles
            .extend(std::iter::repeat_n(style, s.chars().count()));
    }
    fn parse(html: &str) -> Self {
        let token = Regex::new(r#"(?s)<(?:[^<>"']|"[^"]*"|'[^']*')*>|[^<]+|<"#).unwrap();
        let attrs = Regex::new(r#"([A-Za-z-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap();
        let mut page = Self::default();
        let mut stack: Vec<(String, Style)> = vec![];
        let mut style = Style::default();
        let mut skip = String::new();
        let mut lists: Vec<Option<usize>> = vec![];
        let mut block = false;
        let mut empty = true;
        for token in token.find_iter(html) {
            let t = token.as_str();
            if !skip.is_empty() {
                if t.eq_ignore_ascii_case(&skip) {
                    skip.clear()
                }
                continue;
            }
            if !t.starts_with('<') || t == "<" {
                let decoded = html_escape::decode_html_entities(t);
                if empty && decoded.trim().is_empty() && decoded.contains('\n') {
                    continue;
                }
                page.push(&decoded, style);
                empty = false;
                block = true;
                continue;
            }
            let raw = t[1..t.len() - 1].trim().trim_end_matches('/');
            let tag_owned = raw
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let tag = tag_owned.as_str();
            if tag.starts_with('!') || tag.is_empty() {
                continue;
            }
            if raw.starts_with('/') {
                if let Some(idx) = stack.iter().rposition(|(name, _)| name == tag) {
                    style = stack[idx].1;
                    stack.truncate(idx);
                }
                if matches!(tag, "ul" | "ol") {
                    lists.pop();
                }
                if matches!(tag, "td" | "th") {
                    page.push("   ", style)
                }
                if matches!(
                    tag,
                    "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                ) {
                    empty = true
                }
                continue;
            }
            if matches!(tag, "style" | "script" | "head" | "template") {
                skip = format!("</{tag}>");
                continue;
            }
            if tag == "br" {
                if !empty {
                    page.push("\n", style)
                }
                block = true;
                empty = false;
                continue;
            }
            if matches!(
                tag,
                "img" | "hr" | "meta" | "link" | "input" | "col" | "source"
            ) {
                continue;
            }
            if stack.len() < 128 {
                stack.push((tag.to_string(), style))
            }
            if matches!(
                tag,
                "p" | "div"
                    | "li"
                    | "tr"
                    | "blockquote"
                    | "pre"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
            ) {
                if block {
                    page.push("\n", style)
                }
                block = true;
                empty = true;
            }
            match tag {
                "strong" | "b" => style.flags |= B,
                "em" | "i" => style.flags |= I,
                "u" => style.flags |= U,
                "del" | "s" | "strike" => style.flags |= S,
                "mark" => style.flags |= MARK,
                "sub" => style.flags = (style.flags & !SUP) | SUB,
                "sup" => style.flags = (style.flags & !SUB) | SUP,
                "code" | "pre" => style.face = 2,
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    style.heading = tag.as_bytes()[1] - b'0';
                    style.size = STYLES[style.heading as usize].1;
                    style.flags |= B
                }
                "ol" => lists.push(Some(0)),
                "ul" => lists.push(None),
                "li" => {
                    if let Some(list) = lists.last_mut() {
                        if let Some(n) = list {
                            *n += 1;
                            page.push(&format!("{}. ", *n), style)
                        } else {
                            page.push("• ", style)
                        }
                    }
                }
                _ => (),
            }
            let attr = |name: &str| {
                attrs.captures_iter(raw).find_map(|a| {
                    a[1].eq_ignore_ascii_case(name).then(|| {
                        decode_html_attr((2..=4).find_map(|i| a.get(i)).unwrap().as_str())
                    })
                })
            };
            match tag {
                "a" => {
                    if let Some(href) = attr("href").filter(|href| valid_link(href)) {
                        page.links.push(href);
                        style.link = page.links.len().min(u16::MAX as usize) as u16;
                        style.flags |= U;
                        style.color = BLUE;
                    }
                    if let Some(name) = attr("id").or_else(|| attr("name")) {
                        if valid_anchor(&name) {
                            page.bookmarks.push(name);
                            style.bookmark =
                                page.bookmarks.len().min(u16::MAX as usize) as u16;
                        }
                    }
                }
                "sup" => {
                    if let Some(note) = attr("data-footnote") {
                        page.footnotes.push(note);
                        style.footnote =
                            page.footnotes.len().min(u16::MAX as usize) as u16;
                    }
                }
                "ins" => style.change = 1,
                "del" => style.change = 2,
                _ => (),
            }
            if let Some(comment) = attr("data-comment") {
                if !comment.is_empty() {
                    page.comments.push(comment);
                    style.comment = page.comments.len().min(u16::MAX as usize) as u16;
                    style.flags |= MARK;
                }
            }
            for a in attrs.captures_iter(raw) {
                let v = (2..=4).find_map(|i| a.get(i)).unwrap().as_str();
                if a[1].eq_ignore_ascii_case("style") {
                    for pair in v.split(';') {
                        if let Some((key, val)) = pair.split_once(':') {
                            if key.trim() == "text-align" {
                                page.align = match val.trim() {
                                    "center" => Alignment::Center,
                                    "right" => Alignment::Right,
                                    "justify" => Alignment::Justify,
                                    _ => Alignment::Left,
                                };
                            } else {
                                style.css(key.trim(), val.trim())
                            }
                        }
                    }
                } else {
                    style.css(&a[1].to_ascii_lowercase(), v)
                }
            }
        }
        page.refresh();
        page
    }
    fn refresh(&mut self) {
        let start = self.sel.start;
        let pos =
            if self.sel.is_empty() && start > 0 && self.text.chars().nth(start - 1) != Some('\n') {
                start - 1
            } else {
                start
            };
        self.typing = self.styles.get(pos).copied().unwrap_or_default();
    }
    fn paragraphs(&self) -> Range<usize> {
        let chars: Vec<_> = self.text.chars().collect();
        let start = chars[..self.sel.start]
            .iter()
            .rposition(|&c| c == '\n')
            .map_or(0, |i| i + 1);
        let mut end = self.sel.end;
        if !self.sel.is_empty() && chars[end - 1] == '\n' {
            end -= 1;
        }
        end += chars[end..]
            .iter()
            .position(|&c| c == '\n')
            .unwrap_or(chars.len() - end);
        start..end
    }
    fn export(&self) -> String {
        let mut html = String::new();
        let mut pos = 0;
        for paragraph in self.text.split('\n') {
            let heading = self.styles.get(pos).map_or(0, |s| s.heading);
            let tag = ["p", "h1", "h2", "h3", "h4", "h5", "h6"][heading as usize];
            if heading > 0 {
                let slug: String = paragraph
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
                html.push_str(&format!(
                    r#"<{tag} id="{}"{}>"#,
                    html_escape::encode_double_quoted_attribute(&slug),
                    self.align.css()
                ));
            } else {
                html.push_str(&format!("<{tag}{}>", self.align.css()));
            }
            if paragraph.is_empty() {
                html.push_str("<br>");
            }
            let mut start = 0;
            let mut prev = self.styles.get(pos).copied().unwrap_or_default();
            for (i, _) in paragraph.char_indices() {
                let current = self.styles[pos];
                if current != prev {
                    html.push_str(&prev.wrap(&paragraph[start..i], self));
                    start = i;
                    prev = current;
                }
                pos += 1;
            }
            if start < paragraph.len() {
                html.push_str(&prev.wrap(&paragraph[start..], self));
            }
            html.push_str(&format!("</{tag}>"));
            pos += 1;
        }
        html
    }
    fn list(&mut self, numbered: bool) {
        let mut chars: Vec<char> = self.text.chars().collect();
        let mut start = self.sel.start;
        while start > 0 && chars[start - 1] != '\n' {
            start -= 1
        }
        let mut end = self.sel.end.max(start);
        if end > self.sel.start && chars[end - 1] == '\n' {
            end -= 1
        }
        while end < chars.len() && chars[end] != '\n' {
            end += 1
        }
        let mut lines = Vec::new();
        let mut pos = start;
        for (idx, line) in chars[start..end].split(|c| *c == '\n').enumerate() {
            let digits = line.iter().take_while(|c| c.is_ascii_digit()).count();
            let prefix = if line.starts_with(&['•', ' ']) {
                2
            } else if digits > 0 && line[digits..].starts_with(&['.', ' ']) {
                digits + 2
            } else {
                0
            };
            lines.push((pos, prefix, idx + 1));
            pos += line.len() + 1;
        }
        let remove = lines
            .iter()
            .all(|&(_, n, _)| if numbered { n > 2 } else { n == 2 });
        for (i, len, num) in lines.into_iter().rev() {
            let prefix = if remove {
                String::new()
            } else if numbered {
                format!("{num}. ")
            } else {
                "• ".to_string()
            };
            let n = prefix.chars().count();
            chars.splice(i..i + len, prefix.chars());
            self.styles
                .splice(i..i + len, std::iter::repeat_n(self.typing, n));
            end = end - len + n;
        }
        self.text = chars.into_iter().collect();
        self.sel = start..end;
    }
}

struct Buffer<'a> {
    value: &'a mut String,
    marks: &'a RefCell<Vec<Style>>,
    typing: Style,
    before: Option<(String, Vec<Style>)>,
    track: bool,
}
impl Buffer<'_> {
    fn begin(&mut self) {
        if self.before.is_none() {
            self.before = Some((self.value.clone(), self.marks.borrow().clone()))
        }
    }
}
impl TextBuffer for Buffer<'_> {
    fn is_mutable(&self) -> bool {
        true
    }
    fn as_str(&self) -> &str {
        self.value
    }
    fn insert_text(&mut self, s: &str, i: usize) -> usize {
        self.begin();
        let i = i.min(self.marks.borrow().len());
        let n = self.value.insert_text(s, i);
        let mut style = self.typing;
        if self.track {
            style.change = 1;
        }
        self.marks
            .borrow_mut()
            .splice(i..i, std::iter::repeat_n(style, n));
        n
    }
    fn delete_char_range(&mut self, r: Range<usize>) {
        self.begin();
        let len = self.marks.borrow().len();
        let range = r.start.min(len)..r.end.min(len);
        if self.track && !range.is_empty() {
            for style in &mut self.marks.borrow_mut()[range] {
                style.change = 2;
            }
            return;
        }
        self.value.delete_char_range(range.clone());
        self.marks.borrow_mut().drain(range);
    }
}

// TextEdit alinea el rectángulo completo. Al alinear también cada línea dentro
// del rectángulo hay que desplazar tanto el texto como sus posiciones de cursor.
fn align_lines(galley: &mut std::sync::Arc<egui::Galley>, align: Alignment) {
    if galley.rows.len() < 2 {
        return;
    }
    let factor = match align {
        Alignment::Center => 0.5,
        Alignment::Right => 1.,
        _ => return,
    };
    let g = std::sync::Arc::make_mut(galley);
    g.mesh_bounds = egui::Rect::NOTHING;
    for row in &mut g.rows {
        let delta = egui::vec2((g.rect.width() - row.rect.width()) * factor, 0.);
        row.rect = row.rect.translate(delta);
        for glyph in &mut row.glyphs {
            glyph.pos += delta;
        }
        row.visuals.mesh.translate(delta);
        row.visuals.mesh_bounds = row.visuals.mesh_bounds.translate(delta);
        g.mesh_bounds = g.mesh_bounds.union(row.visuals.mesh_bounds);
    }
}

fn layout(
    text: &str,
    styles: &[Style],
    width: f32,
    bold: bool,
    align: Alignment,
    bad: &[Range<usize>],
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    job.justify = align == Alignment::Justify;
    let mut start = 0;
    let mut prev = styles.first().copied().unwrap_or_default();
    let mut append = |s: &str, p: Style, misspelled: bool| {
        let size = p.size as f32;
        let family = p.family(bold);
        let scale = if p.has(SUB | SUP) { 0.75 } else { 1. };
        let display = match p.change {
            1 => Color32::from_rgb(20, 130, 70),
            2 => Color32::from_rgb(195, 64, 48),
            _ if p.has(MARK) => INK,
            _ => look::text(p.color),
        };
        let line = egui::Stroke::new(1., display);
        job.append(
            s,
            0.,
            egui::TextFormat {
                font_id: egui::FontId::new(size * scale, family),
                valign: if p.has(SUP) {
                    egui::Align::Min
                } else if p.has(SUB) {
                    egui::Align::Max
                } else {
                    egui::Align::Center
                },
                color: display,
                line_height: Some(size * p.spacing as f32 / 100.),
                italics: p.has(I),
                underline: if misspelled {
                    egui::Stroke::new(1.6_f32, Color32::from_rgb(205, 45, 45))
                } else if p.has(U) || p.change == 1 {
                    line
                } else {
                    egui::Stroke::NONE
                },
                strikethrough: if p.has(S) || p.change == 2 { line } else { egui::Stroke::NONE },
                background: if p.has(MARK) {
                    Color32::from_rgb(255, 239, 153)
                } else {
                    Color32::TRANSPARENT
                },
                ..Default::default()
            },
        );
    };
    let mut bad_iter = bad.iter().peekable();
    let mut prev_bad = false;
    for (char_idx, ((idx, _), &style)) in text.char_indices().zip(styles).enumerate() {
        while bad_iter.peek().is_some_and(|range| char_idx >= range.end) {
            bad_iter.next();
        }
        let misspelled = bad_iter
            .peek()
            .is_some_and(|range| range.contains(&char_idx));
        if style != prev || misspelled != prev_bad {
            append(&text[start..idx], prev, prev_bad);
            start = idx;
            prev = style;
            prev_bad = misspelled;
        }
    }
    append(&text[start..], prev, prev_bad);
    job
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Undo,
    Redo,
    Toggle(u8),
    Size(u8),
    Face(u8),
    Heading(u8),
    Spacing(u8),
    Align(Alignment),
    List(bool),
    Color(Color32),
    PasteFormat(Style),
    Reset,
}
#[derive(Clone)]
pub struct Editor {
    original: String,
    page: Page,
    undo: Vec<Page>,
    redo: Vec<Page>,
    id: egui::Id,
    warning: bool,
    spell_cache: Option<(u64, crate::spell::Lang, Vec<(Range<usize>, String)>)>,
    height_cache: Option<(u64, u32, f32)>,
    track_changes: bool,
}
impl Editor {
    pub fn new(html: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let warning = Regex::new("(?i)<(img|table|svg|video|iframe)")
            .unwrap()
            .is_match(html);
        Self {
            original: html.to_owned(),
            page: Page::parse(html),
            undo: vec![],
            redo: vec![],
            id: egui::Id::new(("editor", NEXT.fetch_add(1, Ordering::Relaxed))),
            warning,
            spell_cache: None,
            height_cache: None,
            track_changes: false,
        }
    }
    pub fn text(&self) -> String {
        self.page.text.clone()
    }
    pub fn safe_html(&self) -> String {
        self.page.export()
    }
    pub fn html(&self) -> String {
        if self.page.modified {
            self.page.export()
        } else {
            self.original.clone()
        }
    }
    /// Divide el texto al final de la selección sin perder marcas de formato.
    pub fn split(&mut self) -> Option<Self> {
        self.split_at(self.page.sel.end)
    }
    /// Divide el texto en el carácter `at`, conservando formato y selección
    /// (la parte de la selección que cae en la cola pasa a la cola).
    pub fn split_at(&mut self, at: usize) -> Option<Self> {
        if at == 0 || at >= self.page.styles.len() {
            return None;
        }
        let byte = self.page.text.char_indices().nth(at)?.0;
        let sel = self.page.sel.clone();
        let mut tail = Self::new("");
        tail.page.styles = self.page.styles.split_off(at);
        tail.page.text = self.page.text.split_off(byte);
        tail.page.align = self.page.align;
        tail.page.links = self.page.links.clone();
        tail.page.bookmarks = self.page.bookmarks.clone();
        tail.page.footnotes = self.page.footnotes.clone();
        tail.page.comments = self.page.comments.clone();
        tail.page.modified = true;
        tail.page.sel = sel.start.saturating_sub(at)..sel.end.saturating_sub(at);
        tail.page.refresh();
        self.page.sel = sel.start.min(at)..sel.end.min(at);
        self.page.refresh();
        self.page.modified = true;
        self.spell_cache = None;
        self.undo.clear();
        self.redo.clear();
        Some(tail)
    }
    pub fn char_count(&self) -> usize {
        self.page.styles.len()
    }
    pub fn selection(&self) -> Range<usize> {
        self.page.sel.clone()
    }
    /// Pone el foco y el cursor donde marca la selección guardada.
    pub fn focus_at(&self, ui: &egui::Ui) {
        ui.data_mut(|d| d.insert_temp(self.id.with("reveal"),true));
        let mut state = TextEdit::load_state(ui.ctx(), self.id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(self.page.sel.start),
            CCursor::new(self.page.sel.end),
        )));
        state.store(ui.ctx(), self.id);
        ui.memory_mut(|m| m.request_focus(self.id));
    }
    /// Alto que ocuparía el bloque a ese ancho, para paginar sin dibujarlo.
    /// Con caché: paginar pregunta en cada frame y maquetar es lo caro.
    pub fn height(&mut self, ui: &egui::Ui, width: f32) -> f32 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.page.text.hash(&mut hasher);
        for style in &self.page.styles {
            (style.flags, style.face, style.heading, style.spacing, style.size).hash(&mut hasher);
        }
        let key = hasher.finish();
        if let Some((cached, cached_width, height)) = self.height_cache {
            if cached == key && cached_width == width.to_bits() {
                return height;
            }
        }
        let has_bold = ui.fonts(|f| f.families().contains(&egui::FontFamily::Name("Bold".into())));
        let galley = ui.fonts(|f| {
            f.layout_job(layout(
                &self.page.text,
                &self.page.styles,
                width,
                has_bold,
                self.page.align,
                &[],
            ))
        });
        let height = galley.size().y.max(26.);
        self.height_cache = Some((key, width.to_bits(), height));
        height
    }
    // Medir con las mismas fuentes y ancho que usa el editor, también en líneas
    // vacías y palabras sin espacios. Los índices son caracteres, no bytes.
    pub fn fit_rows(&self,ui:&egui::Ui,width:f32,height:f32)->Option<usize>{
        let bold=ui.fonts(|f| f.families().contains(&egui::FontFamily::Name("Bold".into())));
        let galley=ui.fonts(|f|f.layout_job(layout(&self.page.text,&self.page.styles,width,bold,self.page.align,&[])));
        let mut count=0;
        let mut best=None;
        for row in &galley.rows {
            if row.rect.bottom()>height {break;}
            count+=row.char_count_including_newline();
            // Un salto final genera una fila adicional en el fragmento.
            let extra=if row.ends_with_newline {row.rect.height().max(26.)} else {0.};
            if count>0 && count<self.char_count() && row.rect.bottom()+extra<=height {best=Some(count);}
        }
        best
    }

    pub fn edge(&self,ui:&egui::Ui,width:f32,down:bool)->bool {
        let bold=ui.fonts(|f| f.families().contains(&egui::FontFamily::Name("Bold".into())));
        let g=ui.fonts(|f|f.layout_job(layout(&self.page.text,&self.page.styles,width,bold,self.page.align,&[])));
        let row=g.from_ccursor(CCursor::new(self.page.sel.end)).rcursor.row;
        if down {row+1==g.rows.len()} else {row==0}
    }

    /// Palabras mal escritas del bloque, con caché por texto e idioma.
    pub fn misspellings(
        &mut self,
        lang: crate::spell::Lang,
        ignored: &BTreeSet<String>,
    ) -> &[(Range<usize>, String)] {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.page.text.hash(&mut hasher);
        for word in ignored {
            word.hash(&mut hasher);
        }
        let key = hasher.finish();
        let stale = self
            .spell_cache
            .as_ref()
            .is_none_or(|(cached, cached_lang, _)| *cached != key || *cached_lang != lang);
        if stale {
            let found = crate::spell::misspellings(&self.page.text, lang, ignored);
            self.spell_cache = Some((key, lang, found));
        }
        &self.spell_cache.as_ref().unwrap().2
    }
    /// Sustituye todas las apariciones exactas de una palabra, conservando
    /// el formato de la primera letra de cada aparición.
    pub fn replace_all(&mut self, word: &str, replacement: &str) -> usize {
        let ranges: Vec<Range<usize>> = crate::spell::words(&self.page.text)
            .into_iter()
            .filter(|(_, found)| *found == word)
            .map(|(range, _)| range)
            .collect();
        if ranges.is_empty() {
            return 0;
        }
        let mut chars: Vec<char> = self.page.text.chars().collect();
        for range in ranges.iter().rev() {
            let style = self
                .page
                .styles
                .get(range.start)
                .copied()
                .unwrap_or_default();
            chars.splice(range.clone(), replacement.chars());
            self.page.styles.splice(
                range.clone(),
                std::iter::repeat_n(style, replacement.chars().count()),
            );
        }
        self.page.text = chars.into_iter().collect();
        self.page.sel = self.page.sel.start.min(self.page.styles.len())
            ..self.page.sel.end.min(self.page.styles.len());
        self.page.refresh();
        self.page.modified = true;
        self.spell_cache = None;
        self.undo.clear();
        self.redo.clear();
        ranges.len()
    }
    pub fn set_track_changes(&mut self, on: bool) {
        self.track_changes = on;
    }
    pub fn selected_text(&self) -> String {
        self.page
            .text
            .chars()
            .skip(self.page.sel.start)
            .take(self.page.sel.end - self.page.sel.start)
            .collect()
    }
    pub fn select_range(&mut self, range: Range<usize>) {
        let len = self.page.styles.len();
        self.page.sel = range.start.min(len)..range.end.min(len);
        self.page.refresh();
    }
    pub fn headings(&self) -> Vec<(u8, String, usize)> {
        let mut out = Vec::new();
        let mut pos = 0usize;
        for line in self.page.text.split('\n') {
            let heading = self.page.styles.get(pos).map_or(0, |style| style.heading);
            if heading > 0 && !line.trim().is_empty() {
                out.push((heading, line.trim().to_owned(), pos));
            }
            pos += line.chars().count() + 1;
        }
        out
    }
    pub fn find_ranges(
        &self,
        query: &str,
        case_sensitive: bool,
        whole_word: bool,
        regex: bool,
    ) -> Result<Vec<Range<usize>>, String> {
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = if regex {
            query.to_owned()
        } else {
            regex::escape(query)
        };
        let pattern = if whole_word {
            format!(r"\b(?:{pattern})\b")
        } else {
            pattern
        };
        let mut builder = regex::RegexBuilder::new(&pattern);
        builder.case_insensitive(!case_sensitive).unicode(true);
        let finder = builder
            .build()
            .map_err(|error| format!("Expresión no válida: {error}"))?;
        let char_offsets: Vec<usize> = self
            .page
            .text
            .char_indices()
            .map(|(byte, _)| byte)
            .chain([self.page.text.len()])
            .collect();
        let byte_to_char = |byte: usize| {
            char_offsets
                .binary_search(&byte)
                .unwrap_or_else(|index| index.saturating_sub(1))
        };
        Ok(finder
            .find_iter(&self.page.text)
            .filter(|found| !found.as_str().is_empty())
            .map(|found| byte_to_char(found.start())..byte_to_char(found.end()))
            .collect())
    }
    pub fn replace_range(&mut self, range: Range<usize>, replacement: &str) -> bool {
        if range.end > self.page.styles.len() || range.start > range.end {
            return false;
        }
        let old = self.page.clone();
        let style = self
            .page
            .styles
            .get(range.start)
            .copied()
            .unwrap_or(self.page.typing);
        let mut chars: Vec<char> = self.page.text.chars().collect();
        chars.splice(range.clone(), replacement.chars());
        self.page.styles.splice(
            range.clone(),
            std::iter::repeat_n(style, replacement.chars().count()),
        );
        self.page.text = chars.into_iter().collect();
        let end = range.start + replacement.chars().count();
        self.page.sel = range.start..end;
        self.page.refresh();
        self.remember(old);
        self.spell_cache = None;
        self.height_cache = None;
        true
    }
    pub fn replace_ranges(&mut self, ranges: &[Range<usize>], replacement: &str) -> usize {
        let mut count = 0;
        for range in ranges.iter().rev() {
            // replace_range guarda un paso de deshacer por aparición; para
            // «reemplazar todo» se conserva el primero y se fusionan el resto.
            let undo_len = self.undo.len();
            if self.replace_range(range.clone(), replacement) {
                count += 1;
                if count > 1 && self.undo.len() > undo_len {
                    self.undo.pop();
                }
            }
        }
        count
    }
    fn apply_semantic(&mut self, mutate: impl FnOnce(&mut Page) -> u16, kind: u8) -> bool {
        if self.page.sel.is_empty() {
            return false;
        }
        let old = self.page.clone();
        let id = mutate(&mut self.page);
        if id == 0 {
            self.page = old;
            return false;
        }
        for style in &mut self.page.styles[self.page.sel.clone()] {
            match kind {
                0 => {
                    style.link = id;
                    style.flags |= U;
                    style.color = BLUE;
                }
                1 => style.bookmark = id,
                2 => {
                    style.footnote = id;
                    style.flags = (style.flags & !SUB) | SUP;
                }
                _ => {
                    style.comment = id;
                    style.flags |= MARK;
                }
            }
        }
        self.page.refresh();
        self.remember(old);
        true
    }
    pub fn apply_link(&mut self, href: &str) -> bool {
        if !valid_link(href) {
            return false;
        }
        let href = href.trim().to_owned();
        self.apply_semantic(
            |page| {
                page.links.push(href);
                page.links.len().min(u16::MAX as usize) as u16
            },
            0,
        )
    }
    pub fn apply_bookmark(&mut self, name: &str) -> bool {
        if !valid_anchor(name) {
            return false;
        }
        let name = name.trim().to_owned();
        self.apply_semantic(
            |page| {
                page.bookmarks.push(name);
                page.bookmarks.len().min(u16::MAX as usize) as u16
            },
            1,
        )
    }
    pub fn apply_footnote(&mut self, note: &str) -> bool {
        if note.trim().is_empty() {
            return false;
        }
        let note = note.trim().to_owned();
        self.apply_semantic(
            |page| {
                page.footnotes.push(note);
                page.footnotes.len().min(u16::MAX as usize) as u16
            },
            2,
        )
    }
    pub fn apply_comment(&mut self, id: &str) -> bool {
        if id.trim().is_empty() {
            return false;
        }
        let id = id.trim().to_owned();
        self.apply_semantic(
            |page| {
                page.comments.push(id);
                page.comments.len().min(u16::MAX as usize) as u16
            },
            3,
        )
    }
    pub fn remove_comment(&mut self, id: &str) -> bool {
        let Some(index) = self.page.comments.iter().position(|value| value == id) else {
            return false;
        };
        let marker = (index + 1) as u16;
        let old = self.page.clone();
        let mut changed = false;
        for style in &mut self.page.styles {
            if style.comment == marker {
                style.comment = 0;
                changed = true;
            }
        }
        if changed {
            self.remember(old);
            self.spell_cache = None;
            self.height_cache = None;
        }
        changed
    }
    pub fn footnotes(&self) -> Vec<String> {
        self.page.footnotes.clone()
    }
    pub fn insert_at_cursor(&mut self, text: &str) {
        let at = self.page.sel.end;
        self.replace_range(at..at, text);
    }
    pub fn tracked_counts(&self) -> (usize, usize) {
        (
            self.page.styles.iter().filter(|s| s.change == 1).count(),
            self.page.styles.iter().filter(|s| s.change == 2).count(),
        )
    }
    pub fn resolve_changes(&mut self, accept: bool) -> bool {
        if self.tracked_counts() == (0, 0) {
            return false;
        }
        let old = self.page.clone();
        let mut chars = Vec::new();
        let mut styles = Vec::new();
        for (ch, style) in self.page.text.chars().zip(self.page.styles.iter().copied()) {
            let keep = match (style.change, accept) {
                (1, true) | (2, false) | (0, _) => true,
                _ => false,
            };
            if keep {
                chars.push(ch);
                styles.push(Style { change: 0, ..style });
            }
        }
        self.page.text = chars.into_iter().collect();
        self.page.styles = styles;
        self.page.sel = self.page.sel.start.min(self.page.styles.len())
            ..self.page.sel.end.min(self.page.styles.len());
        self.page.refresh();
        self.remember(old);
        self.spell_cache = None;
        self.height_cache = None;
        true
    }
    pub fn focused(&self, ui: &egui::Ui) -> bool {
        ui.memory(|m| m.has_focus(self.id))
    }
    fn remember(&mut self, old: Page) {
        self.undo.push(old);
        self.redo.clear();
        let mut bytes = 0;
        let cap = self
            .undo
            .iter()
            .rev()
            .take(80)
            .take_while(|p| {
                bytes += p.text.len() + p.styles.len() * std::mem::size_of::<Style>();
                bytes <= 32 * 1024 * 1024
            })
            .count()
            .max(1);
        self.undo.drain(..self.undo.len().saturating_sub(cap));
        self.page.modified = true;
    }
    fn apply(&mut self, action: Action) -> bool {
        use Action::*;
        let p = &mut self.page;
        match action {
            Undo => {
                if let Some(old) = self.undo.pop() {
                    self.redo.push(std::mem::replace(p, old));
                    return true;
                } else {
                    return false;
                }
            }
            Redo => {
                if let Some(new) = self.redo.pop() {
                    self.undo.push(std::mem::replace(p, new));
                    return true;
                } else {
                    return false;
                }
            }
            _ => (),
        }
        let range = if matches!(action, Heading(_) | Spacing(_)) {
            p.paragraphs()
        } else {
            p.sel.clone()
        };
        let old = if !range.is_empty() || matches!(action, List(_) | Align(_)) {
            Some(p.clone())
        } else {
            None
        };
        if let List(numbered) = action {
            p.list(numbered)
        } else if let Align(a) = action {
            p.align = a;
        } else {
            let flag_on = match action {
                Toggle(f) if !range.is_empty() => !p.styles[range.clone()].iter().all(|s| s.has(f)),
                Toggle(f) => !p.typing.has(f),
                _ => false,
            };
            for style in std::iter::once(&mut p.typing).chain(&mut p.styles[range]) {
                match action {
                    Toggle(f) => {
                        if flag_on {
                            if f == SUP || f == SUB {
                                style.flags &= !(SUP | SUB);
                            }
                            style.flags |= f
                        } else {
                            style.flags &= !f
                        }
                    }
                    Face(n) => style.face = n,
                    Spacing(n) => style.spacing = n,
                    Heading(n) => {
                        style.heading = n;
                        style.size = STYLES[n as usize].1;
                        if n > 0 {
                            style.flags |= B;
                        } else {
                            style.flags &= !B;
                        }
                    }
                    Size(n) => style.size = n,
                    Color(c) => style.color = c,
                    PasteFormat(source) => {
                        style.flags = source.flags;
                        style.size = source.size;
                        style.color = source.color;
                        style.face = source.face;
                    }
                    // Un cambio visual nunca debe eliminar comentarios, referencias o revisiones.
                    Reset => {
                        *style = Style {
                            link: style.link,
                            bookmark: style.bookmark,
                            comment: style.comment,
                            footnote: style.footnote,
                            change: style.change,
                            ..Style::default()
                        };
                    }
                    _ => (),
                }
            }
        }
        if let Some(old) = old {
            self.remember(old);
            true
        } else {
            false
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        use Action::*;
        let mut act = None;
        let active = self.page.typing;
        // Compartido entre bloques, sin modificar el portapapeles del sistema.
        let format_key = egui::Id::new("brisa-character-format");
        let saved = ui.data_mut(|d| d.get_temp::<Style>(format_key));
        let compact = ui.available_width() < 1120.;
        if ui.memory(|m| m.has_focus(self.id)) {
            ui.input_mut(|input| {
                use egui::{Key, Modifiers as M};
                if input.consume_key(M::COMMAND | M::SHIFT, Key::Z) {
                    act = Some(Redo)
                }
                for (key, op) in [
                    (Key::X, Toggle(S)),
                    (Key::Num7, List(true)),
                    (Key::Num8, List(false)),
                    (Key::L, Align(Alignment::Left)),
                    (Key::E, Align(Alignment::Center)),
                    (Key::R, Align(Alignment::Right)),
                    (Key::J, Align(Alignment::Justify)),
                ] {
                    if input.consume_key(M::COMMAND | M::SHIFT, key) {
                        act = Some(op);
                    }
                }
                for (key, a) in [
                    (Key::B, Toggle(B)),
                    (Key::I, Toggle(I)),
                    (Key::U, Toggle(U)),
                    (Key::Z, Undo),
                    (Key::Y, Redo),
                ] {
                    if input.consume_key(M::COMMAND, key) {
                        act = Some(a)
                    }
                }
            });
        }
        egui::Frame::new()
            .fill(look::panel())
            .stroke(egui::Stroke::new(1., look::line()))
            .corner_radius(14)
            .inner_margin(8)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(4., 5.);
                    ui.spacing_mut().interact_size.y = 31.;
                    ui.spacing_mut().button_padding = egui::vec2(7., 4.);
                    // El lienzo ya muestra su propio historial global.
                    ui.menu_button("Formato", |ui| {
                        if ui.button("Copiar formato de texto")
                            .on_hover_text("Copia fuente, tamaño, color y efectos del primer carácter")
                            .clicked()
                        {
                            ui.data_mut(|d| d.insert_temp(format_key, Style {
                                flags: active.flags,
                                size: active.size,
                                face: active.face,
                                color: active.color,
                                ..Style::default()
                            }));
                            ui.close_menu();
                        }
                        if ui.add_enabled(saved.is_some(), egui::Button::new("Pegar formato de texto")).clicked() {
                            act = saved.map(PasteFormat);
                            ui.close_menu();
                        }
                        ui.separator();
                        for (label, op) in [
                            ("Superíndice", Toggle(SUP)),
                            ("Subíndice", Toggle(SUB)),
                            ("Quitar formato", Reset),
                        ] {
                            if ui.button(label).clicked() {
                                act = Some(op);
                                ui.close_menu();
                            }
                        }
                    });
                    ui.separator();
                    egui::ComboBox::from_id_salt(self.id.with("heading"))
                        .width(if compact { 115. } else { 137. })
                        .selected_text(STYLES[active.heading as usize].0)
                        .show_ui(ui, |ui| {
                            for (i, (name, size)) in STYLES.iter().enumerate() {
                                let label = RichText::new(*name).size((*size as f32).min(24.));
                                if ui
                                    .selectable_label(
                                        active.heading == i as u8,
                                        if i == 0 { label } else { label.strong() },
                                    )
                                    .clicked()
                                {
                                    act = Some(Heading(i as u8))
                                }
                            }
                        })
                        .response
                        .on_hover_text("Estilo de párrafo");
                    let face_idx = (active.face as usize).min(crate::fonts::FACES.len() - 1);
                    egui::ComboBox::from_id_salt(self.id.with("face"))
                        .width(if compact { 128. } else { 174. })
                        .height(430.)
                        .selected_text(crate::fonts::FACES[face_idx].name)
                        .show_ui(ui, |ui| {
                            let registered = ui.fonts(|f| {
                                f.families()
                                    .contains(&egui::FontFamily::Name("Bold".into()))
                            });
                            for (i, face) in crate::fonts::FACES.iter().enumerate() {
                                let family = Style {
                                    face: i as u8,
                                    ..Default::default()
                                }
                                .family(registered);
                                if ui
                                    .selectable_label(
                                        face_idx == i,
                                        RichText::new(face.name).family(family).size(16.),
                                    )
                                    .clicked()
                                {
                                    act = Some(Face(i as u8));
                                }
                            }
                        })
                        .response
                        .on_hover_text(format!(
                            "Tipo de letra · {} familias disponibles",
                            crate::fonts::FACES.len()
                        ));
                    if ui.add_enabled(active.size > 9, egui::Button::new("−").frame(false))
                        .on_hover_text("Reducir un píxel").clicked()
                    {
                        act = Some(Size(active.size.saturating_sub(1).max(9)));
                    }
                    egui::ComboBox::from_id_salt(self.id.with("size"))
                        .width(65.)
                        .selected_text(format!("{} px", active.size))
                        .show_ui(ui, |ui| {
                            for n in [
                                9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 22, 24, 26, 28, 30,
                                32, 36, 40, 44, 48, 54, 60, 64, 72,
                            ] {
                                if ui
                                    .selectable_label(active.size == n, format!("{n} px"))
                                    .clicked()
                                {
                                    act = Some(Size(n))
                                }
                            }
                        })
                        .response
                        .on_hover_text("Tamaño del texto");
                    if ui.add_enabled(active.size < 72, egui::Button::new("+").frame(false))
                        .on_hover_text("Aumentar un píxel").clicked()
                    {
                        act = Some(Size(active.size.saturating_add(1).min(72)));
                    }
                    ui.separator();
                    for (f, label, tip) in [
                        (B, RichText::new("N").strong(), "Negrita · Ctrl+B"),
                        (I, RichText::new("K").italics(), "Cursiva · Ctrl+I"),
                        (U, RichText::new("S").underline(), "Subrayado · Ctrl+U"),
                        (S, RichText::new("T").strikethrough(), "Tachado · Ctrl+Mayús+X"),
                        (
                            MARK,
                            RichText::new("ab")
                                .background_color(Color32::from_rgb(255, 239, 153))
                                .color(INK),
                            "Resaltar",
                        ),
                    ] {
                        if ui
                            .add_sized(egui::vec2(31., 31.),
                                egui::SelectableLabel::new(active.has(f), label.size(16.)))
                            .on_hover_text(tip)
                            .clicked()
                        {
                            act = Some(Toggle(f))
                        }
                    }
                    ui.menu_button(
                        RichText::new("A")
                            .size(17.)
                            .color(look::text(active.color))
                            .underline(),
                        |ui| {
                            ui.small("Color de texto");
                            let colors = [
                                ("Tinta", INK),
                                ("Azul", BLUE),
                                ("Verde", Color32::from_rgb(10, 120, 87)),
                                ("Rojo", Color32::from_rgb(191, 49, 65)),
                                ("Violeta", Color32::from_rgb(133, 61, 190)),
                                ("Naranja", Color32::from_rgb(200, 80, 14)),
                                ("Turquesa", Color32::from_rgb(0, 115, 140)),
                                ("Rosa", Color32::from_rgb(185, 33, 99)),
                                ("Gris", Color32::from_rgb(97, 105, 121)),
                                ("Negro", Color32::BLACK),
                                ("Marrón", Color32::from_rgb(125, 78, 40)),
                                ("Índigo", Color32::from_rgb(67, 56, 202)),
                            ];
                            for row in colors.chunks(4) {
                                ui.horizontal(|ui| {
                                    for &(name, c) in row {
                                        let (rect, response) = ui.allocate_exact_size(
                                            egui::vec2(30., 30.), egui::Sense::click());
                                        if response.hovered() || c == active.color {
                                            ui.painter().circle_stroke(rect.center(), 13.,
                                                egui::Stroke::new(2., look::accent()));
                                        }
                                        ui.painter().circle_filled(rect.center(), 10., c);
                                        if response.on_hover_text(name).clicked() {
                                            act = Some(Color(c));
                                            ui.close_menu();
                                        }
                                    }
                                });
                            }
                        },
                    )
                    .response
                    .on_hover_text("Color del texto");
                    ui.separator();
                    egui::ComboBox::from_id_salt(self.id.with("align"))
                        .width(106.)
                        .selected_text(self.page.align.label())
                        .show_ui(ui, |ui| {
                            for a in [
                                Alignment::Left,
                                Alignment::Center,
                                Alignment::Right,
                                Alignment::Justify,
                            ] {
                                if ui
                                    .selectable_label(self.page.align == a, a.label())
                                    .clicked()
                                {
                                    act = Some(Align(a));
                                }
                            }
                        })
                        .response
                        .on_hover_text("Alineación del bloque · Ctrl+Mayús+L / E / R / J");
                    egui::ComboBox::from_id_salt(self.id.with("line"))
                        .width(74.)
                        .selected_text(format!("{} %", active.spacing))
                        .show_ui(ui, |ui| {
                            for n in [100, 115, 125, 145, 150, 175, 200, 250] {
                                if ui
                                    .selectable_label(active.spacing == n, format!("{n} %"))
                                    .clicked()
                                {
                                    act = Some(Spacing(n));
                                }
                            }
                        })
                        .response
                        .on_hover_text("Interlineado del párrafo");
                    ui.separator();
                    for (action, label, tip) in [
                        (List(false), "•  Lista", "Viñetas · Ctrl+Mayús+8"),
                        (List(true), "1.  Lista", "Numeración · Ctrl+Mayús+7"),
                    ] {
                        if ui
                            .selectable_label(false, label)
                            .on_hover_text(tip)
                            .clicked()
                        {
                            act = Some(action)
                        }
                    }
                });
            });
        act
    }
    fn next_list_item(&mut self) -> bool {
        let at = self.page.sel.end;
        if !self.page.sel.is_empty() || self.page.paragraphs().end != at { return false; }
        let line = self.page.text.chars().take(at).collect::<String>();
        let line = line.rsplit('\n').next().unwrap_or_default();
        let (prefix, empty) = if let Some(rest) = line.strip_prefix("• ") {
            ("• ".to_owned(), rest.is_empty())
        } else if let Some((num, rest)) = line.split_once(". ") {
            let Some(n) = num.parse::<u32>().ok().and_then(|n| n.checked_add(1)) else { return false; };
            (format!("{n}. "), rest.is_empty())
        } else { return false; };
        if empty {
            self.replace_range(at-line.chars().count()..at, "");
        } else {
            self.insert_at_cursor(&format!("\n{prefix}"));
        }
        let end = self.selection().end;
        self.select_range(end..end);
        true
    }

    pub fn mail_controls(&mut self, ui: &mut egui::Ui, url: &mut String) -> bool {
        use Action::*;
        let mut action = None;
        if self.focused(ui) && ui.input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::Enter))
            && self.next_list_item() {
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            self.focus_at(ui);
            return true;
        }
        if self.focused(ui) {
            ui.input_mut(|input| {
                for (key, op) in [(egui::Key::B, Toggle(B)), (egui::Key::I, Toggle(I)),
                    (egui::Key::U, Toggle(U)), (egui::Key::Z, Undo), (egui::Key::Y, Redo)] {
                    if input.consume_key(egui::Modifiers::COMMAND, key) {
                        action = Some(op);
                    }
                }
            });
        }
        for (label, flag, hint) in [
            (egui::RichText::new("N").strong(), B, "Negrita · Ctrl+B"),
            (egui::RichText::new("K").italics(), I, "Cursiva · Ctrl+I"),
            (egui::RichText::new("S").underline(), U, "Subrayado · Ctrl+U"),
        ] {
            if ui.selectable_label(self.page.typing.has(flag), label).on_hover_text(hint).clicked() {
                action = Some(Toggle(flag));
            }
        }
        ui.separator();
        for (label, op) in [("• Lista", List(false)), ("1. Lista", List(true))] {
            if ui.button(label).clicked() { action = Some(op); }
        }
        let mut changed = false;
        ui.menu_button("Insertar", |ui| {
            if ui.button("Cita").clicked() {
                let start = self.page.paragraphs().start;
                self.replace_range(start..start, "❯ ");
                self.select_range(start+2..start+2);
                changed = true;
                ui.close_menu();
            }
            if ui.button("Código").clicked() {
                action = Some(Face(if self.page.typing.face == 2 {0} else {2}));
                ui.close_menu();
            }
            ui.separator();
            ui.label("Enlace");
            ui.add(TextEdit::singleline(url).hint_text("https://…").desired_width(230.));
            if ui.add_enabled(valid_link(url), egui::Button::new("Aplicar enlace")).clicked() {
                if self.selection().is_empty() { self.insert_at_cursor(url.trim()); }
                changed = self.apply_link(url);
                url.clear();
                ui.close_menu();
            }
        });
        if let Some(op) = action {
            let collapsed = self.selection().is_empty();
            changed = self.apply(op);
            if collapsed && matches!(op, List(_)) {
                let end = self.selection().end;
                self.select_range(end..end);
            }
            self.focus_at(ui);
        } else if changed { self.focus_at(ui); }
        changed
    }
    pub fn controls(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        let action = self.toolbar(ui);
        if action.is_none() && !self.track_changes && self.focused(ui)
            && ui.input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::Enter))
            && self.next_list_item()
        {
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            self.focus_at(ui);
            changed = true;
        }
        if let Some(action) = action {
            let collapsed = self.selection().is_empty();
            changed = self.apply(action);
            if collapsed && matches!(action, Action::List(_)) {
                let end = self.selection().end;
                self.select_range(end..end);
            }
            let mut state = TextEdit::load_state(ui.ctx(), self.id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(self.page.sel.start),
                CCursor::new(self.page.sel.end),
            )));
            state.store(ui.ctx(), self.id);
            ui.memory_mut(|m| m.request_focus(self.id));
        }
        if self.warning {
            ui.small("Al editar se conservarán el texto y sus estilos básicos. Se perderán imágenes, enlaces y diseños avanzados.");
        }
        changed
    }
    pub fn body(
        &mut self,
        ui: &mut egui::Ui,
        rows: usize,
        spell: Option<(crate::spell::Lang, &BTreeSet<String>)>,
    ) -> bool {
        let mut changed = false;
        let has_bold = ui.fonts(|f| {
            f.families()
                .contains(&egui::FontFamily::Name("Bold".into()))
        });
        let bad: Vec<Range<usize>> = match spell {
            Some((lang, ignored)) => self
                .misspellings(lang, ignored)
                .iter()
                .map(|(range, _)| range.clone())
                .collect(),
            None => Vec::new(),
        };
        let p = &mut self.page;
        let marks = RefCell::new(std::mem::take(&mut p.styles));
        let mut buf = Buffer {
            value: &mut p.text,
            marks: &marks,
            typing: p.typing,
            before: None,
            track: self.track_changes,
        };
        let mut layouter = |ui: &egui::Ui, s: &str, w: f32| {
            let mut galley =
                ui.fonts(|f| f.layout_job(layout(s, &marks.borrow(), w, has_bold, p.align, &bad)));
            align_lines(&mut galley, p.align);
            galley
        };
        let output = TextEdit::multiline(&mut buf)
            .id(self.id)
            .cursor_at_end(false)
            .desired_width(f32::INFINITY)
            .horizontal_align(match p.align {
                Alignment::Center => egui::Align::Center,
                Alignment::Right => egui::Align::Max,
                _ => egui::Align::Min,
            })
            .desired_rows(rows)
            .font(egui::FontId::proportional(17.))
            .frame(false)
            .margin(0)
            .layouter(&mut layouter)
            .show(ui);
        if ui.data_mut(|d| d.remove_temp::<bool>(self.id.with("reveal"))).unwrap_or(false) {
            if let Some(range)=output.cursor_range {
                let caret=output.galley.pos_from_cursor(&range.primary)
                    .translate(output.galley_pos.to_vec2());
                ui.scroll_to_rect(caret.expand2(egui::vec2(0.,18.)),None);
            }
        }
        let old = buf.before.map(|(text, styles)| {
            let mut old = p.clone();
            old.text = text;
            old.styles = styles;
            old
        });
        p.styles = marks.into_inner();
        if let Some(cursor) = output.cursor_range {
            let r = cursor.as_sorted_char_range();
            let n = p.styles.len();
            let sel = r.start.min(n)..r.end.min(n);
            if sel != p.sel {
                p.sel = sel;
                p.refresh()
            }
        }
        if let Some(old) = old {
            self.remember(old);
            changed = true
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn character_format_keeps_annotations_and_undo() {
        let mut editor = Editor::new("café");
        editor.select_range(0..4);
        editor.page.styles[1].comment = 2;
        editor.page.styles[1].change = 1;
        editor.page.styles[0].flags = B;
        editor.page.refresh();
        assert!(editor.apply(Action::Toggle(B)));
        assert!(editor.page.styles.iter().all(|style| style.has(B)));
        assert!(editor.apply(Action::PasteFormat(Style {
            flags: I, size: 23, link: 7, ..Style::default()
        })));
        assert_eq!(editor.page.styles[1].link, 0);
        assert!(editor.apply(Action::Reset));
        assert_eq!(editor.page.styles[1].comment, 2);
        assert_eq!(editor.page.styles[1].change, 1);
        assert!(editor.apply(Action::Undo));
        assert_eq!(editor.page.styles[1].size, 23);
    }

    #[test]
    fn edit_unicode() {
        let src = "<p>Hola <b>Ñú</b></p><p>Dos</p>";
        let mut e = Editor::new(src);
        assert_eq!(e.html(), src);
        assert_eq!(e.text(), "Hola Ñú\nDos");
        e.page.sel = 5..7;
        e.page.refresh();
        assert!(e.apply(Action::Toggle(I)));
        assert!(e.html().contains("<em><strong>Ñú</strong></em>"));
        assert!(e.apply(Action::Undo));
        assert_eq!(e.html(), src);
        e.page.sel = 0..11;
        e.apply(Action::List(true));
        assert_eq!(e.text(), "1. Hola Ñú\n2. Dos");
        e.apply(Action::List(true));
        assert_eq!(e.text(), "Hola Ñú\nDos");
    }
    #[test]
    fn headings_and_fonts_persist() {
        let mut e = Editor::new("<p>Música y café</p><p>Texto</p>");
        e.page.sel = 3..3;
        assert!(e.apply(Action::Heading(3)));
        e.page.sel = 0..6;
        e.apply(Action::Spacing(175));
        e.apply(Action::Face(1));
        e.apply(Action::Toggle(SUP));
        e.apply(Action::Align(Alignment::Center));
        let html = e.html();
        assert!(html.contains(r#"<h3 id="musica-y-cafe" style="text-align:center">"#), "{html}");
        assert!(html.contains("line-height:1.75"));
        assert!(html.contains("Liberation Serif"));
        assert!(html.contains("<sup>"));
        let mut loaded = Editor::new(&html);
        assert_eq!(loaded.safe_html(), html);
        loaded.page.sel = 6..6;
        let tail = loaded.split().unwrap();
        assert_eq!(loaded.text(), "Música");
        assert_eq!(tail.text(), " y café\nTexto");
        assert!(tail.html().contains("<h3"));
    }
    #[test]
    fn fuentes_ampliadas_persist() {
        let mut e = Editor::new("<p>Hola</p>");
        e.page.sel = 0..4;
        let idx = crate::fonts::FACES
            .iter()
            .position(|f| f.name == "Lato")
            .unwrap() as u8;
        assert!(e.apply(Action::Face(idx)));
        let html = e.html();
        assert!(html.contains("font-family:Lato,sans-serif;"), "{html}");
        let loaded = Editor::new(&html);
        assert_eq!(crate::fonts::face(loaded.page.styles[0].face as usize).name, "Lato");
    }
    #[test]
    fn shorter_lines_align_with_cursor() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            let p = Page::parse("<p>Hola</p><p>Una segunda línea</p>");
            let mut g = ctx
                .fonts(|f| f.layout_job(layout(&p.text, &p.styles, 500., false, Alignment::Right, &[])));
            align_lines(&mut g, Alignment::Right);
            assert_eq!(g.rows.len(), 2);
            assert!((g.rows[0].rect.right() - g.rows[1].rect.right()).abs() < 0.01);
            assert!(g.rows[0].glyphs[0].pos.x > 0.);
        });
    }
    #[test]
    fn native_keystrokes() {
        let ctx = egui::Context::default();
        let mut e = Editor::new("");
        let frame = |e: &mut Editor, events: Vec<egui::Event>| {
            let mut changed = false;
            let _ = ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.memory_mut(|m| m.request_focus(e.id));
                        changed |= e.controls(ui);
                        changed |= e.body(ui, 10, None);
                    });
                },
            );
            changed
        };
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        assert!(!frame(&mut e, vec![]));
        frame(&mut e, vec![key(egui::Key::B)]);
        assert!(frame(&mut e, vec![egui::Event::Text("Éxito".into())]));
        assert_eq!(e.html(), "<p><strong>Éxito</strong></p>");
        assert!(frame(&mut e, vec![key(egui::Key::Z)]));
        assert_eq!(e.text(), "");
        assert!(frame(&mut e, vec![key(egui::Key::Y)]));
        assert_eq!(e.text(), "Éxito");
    }
}

#[test]
fn mail_list_enter() {
    for (first, next) in [("• café", "• "), ("9. café", "10. ")] {
        let mut e = Editor::new(first);
        let end = e.char_count();
        e.select_range(end..end);
        assert!(e.next_list_item());
        assert_eq!(e.text(), format!("{first}\n{next}"));
        assert!(e.next_list_item());
        assert_eq!(e.text(), format!("{first}\n"));
    }
}
