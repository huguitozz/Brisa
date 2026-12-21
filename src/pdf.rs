//! PDF con fuentes TrueType incrustadas, tablas, imágenes y enlaces locales.
use anyhow::{Result, ensure};
use std::io::Write;

fn winansi(c: char) -> u8 {
    match c {
        ' '..='~' | '\u{a0}'..='ÿ' => c as u8,
        _ => "€�‚ƒ„…†‡ˆ‰Š‹Œ�Ž��‘’“”•–—˜™š›œ�žŸ"
            .chars()
            .position(|x| x == c && x != '�')
            .map_or(b'?', |i| 128 + i as u8),
    }
}

fn width(c: u8) -> usize {
    const ASCII: [usize; 95] = [
        278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556,
        556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722,
        722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722,
        667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556,
        556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500,
        500, 334, 260, 334, 584,
    ];
    match c {
        32..=126 => ASCII[(c - 32) as usize],
        160..=161 | 204..=207 | 236..=239 => 278,
        192..=197 | 200..=203 | 221 => 667,
        199 | 209 | 217..=220 => 722,
        210..=214 => 778,
        128 | 171 | 187 | 191 | 224..=229 | 231..=235 | 241..=246 | 249..=252 => 556,
        _ => 1015, // Estimación conservadora para los demás glifos.
    }
}

fn object(pdf: &mut Vec<u8>, offsets: &mut Vec<usize>) -> Result<()> {
    offsets.push(pdf.len());
    writeln!(pdf, "{} 0 obj", offsets.len())?;
    Ok(())
}

// --- Fuentes TrueType incrustadas -------------------------------------------
// Se incrusta el archivo completo de cada variante usada (sin subconjunto)
// con codificación Identity-H y mapa ToUnicode, para que el texto se vea
// igual y siga siendo seleccionable/buscable.
struct Ttf {
    data: &'static [u8],
    units: f32,
    ascent: i16,
    descent: i16,
    glyphs: u16,
    cmap: usize,
    cmap_format: u16,
    hmtx: usize,
    hmetrics: u16,
}
fn be16(data: &[u8], at: usize) -> u16 {
    data.get(at..at + 2)
        .map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
        .unwrap_or_default()
}
fn be32(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4)
        .map(|bytes| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        .unwrap_or_default()
}
impl Ttf {
    fn parse(data: &'static [u8]) -> Option<Self> {
        if data.len() < 12 {
            return None;
        }
        let count = be16(data, 4) as usize;
        let table = |tag: &[u8; 4]| {
            (0..count).find_map(|i| {
                let at = 12 + i * 16;
                (data.get(at..at + 4) == Some(tag.as_slice()))
                    .then(|| be32(data, at + 8) as usize)
            })
        };
        let head = table(b"head")?;
        let hhea = table(b"hhea")?;
        let maxp = table(b"maxp")?;
        let cmap_table = table(b"cmap")?;
        let hmtx = table(b"hmtx")?;
        let subtables = be16(data, cmap_table + 2) as usize;
        let mut chosen = None;
        for i in 0..subtables {
            let at = cmap_table + 4 + i * 8;
            let platform = be16(data, at);
            let encoding = be16(data, at + 2);
            let offset = cmap_table + be32(data, at + 4) as usize;
            let format = be16(data, offset);
            let score = match (platform, encoding, format) {
                (3, 10, 12) => 4,
                (0, _, 12) => 3,
                (3, 1, 4) => 2,
                (0, _, 4) => 1,
                _ => 0,
            };
            if score > 0 && chosen.is_none_or(|(best, _, _)| score > best) {
                chosen = Some((score, offset, format));
            }
        }
        let (_, cmap, cmap_format) = chosen?;
        Some(Self {
            data,
            units: be16(data, head + 18) as f32,
            ascent: be16(data, hhea + 4) as i16,
            descent: be16(data, hhea + 6) as i16,
            glyphs: be16(data, maxp + 4),
            cmap,
            cmap_format,
            hmtx,
            hmetrics: be16(data, hhea + 34),
        })
    }
    fn glyph(&self, ch: char) -> u16 {
        let code = ch as u32;
        match self.cmap_format {
            12 => {
                let groups = be32(self.data, self.cmap + 12) as usize;
                let (mut lo, mut hi) = (0usize, groups);
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let at = self.cmap + 16 + mid * 12;
                    let start = be32(self.data, at);
                    let end = be32(self.data, at + 4);
                    if code < start {
                        hi = mid;
                    } else if code > end {
                        lo = mid + 1;
                    } else {
                        return (be32(self.data, at + 8) + code - start) as u16;
                    }
                }
                0
            }
            4 => {
                if code > 0xffff {
                    return 0;
                }
                let seg_count = be16(self.data, self.cmap + 6) as usize / 2;
                let ends = self.cmap + 14;
                let starts = ends + 2 * seg_count + 2;
                let deltas = starts + 2 * seg_count;
                let offsets = deltas + 2 * seg_count;
                for i in 0..seg_count {
                    if code <= be16(self.data, ends + 2 * i) as u32 {
                        let start = be16(self.data, starts + 2 * i) as u32;
                        if code < start {
                            return 0;
                        }
                        let delta = be16(self.data, deltas + 2 * i) as i16 as i32;
                        let offset = be16(self.data, offsets + 2 * i) as usize;
                        if offset == 0 {
                            return ((code as i32 + delta) & 0xffff) as u16;
                        }
                        let at = offsets + 2 * i + offset + 2 * (code - start) as usize;
                        let glyph = be16(self.data, at);
                        return if glyph == 0 {
                            0
                        } else {
                            ((glyph as i32 + delta) & 0xffff) as u16
                        };
                    }
                }
                0
            }
            _ => 0,
        }
    }
    fn advance(&self, glyph: u16) -> f32 {
        let index = glyph.min(self.hmetrics.saturating_sub(1)) as usize;
        be16(self.data, self.hmtx + index * 4) as f32 * 1000. / self.units.max(1.)
    }
}
fn ttf(face: usize, bold: bool) -> Option<std::sync::Arc<Ttf>> {
    use std::collections::HashMap;
    thread_local! {
        static CACHE: std::cell::RefCell<HashMap<(usize,bool), Option<std::sync::Arc<Ttf>>>> =
            std::cell::RefCell::new(HashMap::new());
    }
    CACHE.with(|cache| {
        cache
            .borrow_mut()
            .entry((face, bold))
            .or_insert_with(|| {
                let item = crate::fonts::face(face);
                Ttf::parse(if bold { item.bold } else { item.regular })
                    .map(std::sync::Arc::new)
            })
            .clone()
    })
}

use base64::{Engine, engine::general_purpose::STANDARD};
use roxmltree::Node;
const FONT_NAMES: [&str; 12] = [
    "Helvetica",
    "Helvetica-Bold",
    "Helvetica-Oblique",
    "Helvetica-BoldOblique",
    "Times-Roman",
    "Times-Bold",
    "Times-Italic",
    "Times-BoldItalic",
    "Courier",
    "Courier-Bold",
    "Courier-Oblique",
    "Courier-BoldOblique",
];

#[derive(Clone, Copy, PartialEq)]
struct Style {
    font: usize,
    face: usize,
    bold: bool,
    italic: bool,
    link: u16,
    size: f32,
    color: u32,
    underline: bool,
    strike: bool,
    mark: bool,
    align: f32,
    spacing: f32,
    shift: f32,
    justify: bool,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            font: 0,
            face: 0,
            bold: false,
            italic: false,
            link: 0,
            size: 12.,
            color: 0x19253d,
            underline: false,
            strike: false,
            mark: false,
            align: 0.,
            spacing: 1.45,
            shift: 0.,
            justify: false,
        }
    }
}
impl Style {
    fn child(mut self, n: Node) -> Self {
        match n.tag_name().name() {
            "strong" | "b" => { self.font |= 1; self.bold = true; }
            "em" | "i" => { self.font |= 2; self.italic = true; }
            "u" => self.underline = true,
            "s" | "del" => self.strike = true,
            "mark" => self.mark = true,
            "sup" | "sub" => {
                self.shift = self.size * if n.has_tag_name("sup") { 0.35 } else { -0.18 };
                self.size *= 0.72;
            }
            h @ ("h1" | "h2" | "h3" | "h4" | "h5" | "h6") => {
                self.font |= 1;
                self.bold = true;
                self.size = [24., 20., 17., 15., 13., 12.][(h.as_bytes()[1] - b'1') as usize];
            }
            _ => (),
        }
        for (k, v) in n
            .attribute("style")
            .unwrap_or_default()
            .split(';')
            .filter_map(|s| s.split_once(':'))
        {
            let v = v.trim().to_ascii_lowercase();
            match k.trim() {
                "font-size" => {
                    if let Ok(x) = v
                        .trim_end_matches("px")
                        .trim_end_matches("pt")
                        .parse::<f32>()
                    {
                        if x.is_finite() {
                            self.size =
                                (x * if v.ends_with("pt") { 1. } else { 0.75 }).clamp(6., 54.)
                        }
                    }
                }
                "color" => {
                    if let Some(c) = v
                        .strip_prefix('#')
                        .filter(|c| c.len() == 6)
                        .and_then(|c| u32::from_str_radix(c, 16).ok())
                    {
                        self.color = c
                    }
                }
                "font-family" => {
                    self.face = crate::fonts::find(&v);
                    self.font = (self.font & 3)
                        + if v.contains("mono") || v.contains("courier") {
                            8
                        } else if v.contains("times") || v.contains("serif") && !v.contains("sans")
                        {
                            4
                        } else {
                            0
                        }
                }
                "text-align" => {
                    self.justify = v == "justify";
                    self.align = match v.as_str() {
                        "center" => 0.5,
                        "right" => 1.,
                        _ => 0.,
                    }
                }
                "font-weight" if matches!(v.as_str(), "bold" | "700") => { self.font |= 1; self.bold = true; }
                "font-weight" if v == "normal" => { self.font &= !1; self.bold = false; }
                "font-style" if v == "italic" => { self.font |= 2; self.italic = true; }
                "line-height" => {
                    if let Ok(x) = v.parse::<f32>() {
                        if x.is_finite() {
                            self.spacing = x.clamp(1.05, 3.)
                        }
                    }
                }
                _ => (),
            }
        }
        self
    }
    fn advance(self, ch: char) -> f32 {
        if let Some(font) = ttf(self.face, self.bold) {
            let glyph = font.glyph(ch);
            if glyph != 0 || ch == ' ' {
                return self.size * font.advance(glyph) / 1000.;
            }
        }
        if self.font >= 8 {
            0.6 * self.size
        } else {
            let w = width(winansi(ch)) as f32;
            self.size * (if self.bold { w * 1.08 } else { w }) / 1000.
        }
    }
}

struct Page {
    stream: Vec<u8>,
    images: Vec<usize>,
    setup: crate::canvas::PageSetup,
    links: Vec<(f32, f32, f32, f32, String)>,
}
impl Default for Page {
    fn default() -> Self {
        Self {
            stream: Vec::new(),
            images: Vec::new(),
            setup: crate::canvas::PageSetup::default(),
            links: Vec::new(),
        }
    }
}
struct Picture {
    data: Vec<u8>,
    w: u32,
    h: u32,
}
struct Book {
    pages: Vec<Page>,
    page: Page,
    y: f32,
    pictures: Vec<Picture>,
    bytes: usize,
    setup: crate::canvas::PageSetup,
    links: Vec<String>,
    fonts_used: std::collections::BTreeSet<(usize, bool)>,
    font_chars: std::collections::BTreeMap<(usize, bool), std::collections::BTreeSet<char>>,
}
impl Book {
    fn page_size(&self) -> (f32, f32) {
        let (w, h) = self.setup.dimensions_mm();
        (w * 72. / 25.4, h * 72. / 25.4)
    }
    fn margin(&self) -> f32 {
        self.setup.margin_mm * 72. / 25.4
    }
    fn left(&self) -> f32 {
        self.margin()
    }
    fn width(&self) -> f32 {
        (self.page_size().0 - 2. * self.margin()).max(80.)
    }
    fn top(&self) -> f32 {
        self.page_size().1 - self.margin() - 18.
    }
    fn bottom(&self) -> f32 {
        self.margin() + 18.
    }
    fn new_page(&mut self) {
        let mut page = std::mem::take(&mut self.page);
        page.setup = self.setup.clone();
        self.pages.push(page);
        self.page.setup = self.setup.clone();
        self.y = self.top();
    }
}

fn literal(out: &mut Vec<u8>, chars: impl Iterator<Item = u8>) {
    out.push(b'(');
    for b in chars {
        if matches!(b, b'(' | b')' | b'\\') {
            out.push(b'\\')
        }
        out.push(b);
    }
    out.extend_from_slice(b") Tj ET\n");
}

fn glyph_text(out: &mut Vec<u8>, run: &[(char, Style)], style: Style) {
    out.push(b'<');
    if let Some(font) = ttf(style.face, style.bold) {
        for (ch, _) in run {
            let glyph = font.glyph(*ch);
            let glyph = if glyph == 0 && *ch != ' ' {
                font.glyph('?')
            } else {
                glyph
            };
            out.extend_from_slice(format!("{glyph:04X}").as_bytes());
        }
    }
    out.extend_from_slice(b"> Tj ET\n");
}

type Line = Vec<(char, Style)>;
impl Book {
    fn space(&mut self, h: f32) -> Result<f32> {
        if self.y - h < self.bottom() {
            self.new_page();
            ensure!(self.pages.len() < 5000, "El PDF supera las 5000 páginas.");
        }
        self.y -= h;
        Ok(self.y)
    }
    fn line(&mut self, line: &[(char, Style)], base: Style, wrapped: bool) -> Result<()> {
        let h = line.iter().map(|(_, s)| s.size * s.spacing).fold(
            if line.is_empty() {
                base.size * base.spacing
            } else {
                0.
            },
            f32::max,
        );
        let y = self.space(h)? + h * 0.2;
        let extra = self.width() - line.iter().map(|(b, s)| s.advance(*b)).sum::<f32>();
        let mut x = self.left() + base.align * extra;
        let spaces = line.iter().filter(|x| x.0 == ' ').count();
        let stretch = if wrapped && base.justify && spaces > 0 {
            extra / spaces as f32
        } else {
            0.
        };
        for run in line.chunk_by(|a, b| a.1 == b.1) {
            let s = run[0].1;
            let y = y + s.shift;
            let w: f32 = run
                .iter()
                .map(|(b, _)| s.advance(*b) + if *b == ' ' { stretch } else { 0. })
                .sum();
            self.fonts_used.insert((s.face, s.bold));
            self.font_chars
                .entry((s.face, s.bold))
                .or_default()
                .extend(run.iter().map(|(ch, _)| *ch));
            if s.link != 0 {
                if let Some(href) = self.links.get(s.link as usize - 1).cloned() {
                    self.page
                        .links
                        .push((x, y - s.size * 0.25, x + w, y + s.size, href));
                }
            }
            if s.mark {
                writeln!(
                    self.page.stream,
                    "1 .94 .6 rg {x:.2} {:.2} {w:.2} {:.2} re f",
                    y - s.size * 0.2,
                    s.size * 1.1
                )?;
            }
            let c = s.color;
            if s.italic {
                writeln!(
                    self.page.stream,
                    "{:.3} {:.3} {:.3} rg BT {stretch:.2} Tw /E{}_{} {:.2} Tf 1 0 0.18 1 {x:.2} {y:.2} Tm",
                    (c >> 16) as f32 / 255.,
                    ((c >> 8) & 255) as f32 / 255.,
                    (c & 255) as f32 / 255.,
                    s.face,
                    u8::from(s.bold),
                    s.size
                )?;
            } else {
                writeln!(
                    self.page.stream,
                    "{:.3} {:.3} {:.3} rg BT {stretch:.2} Tw /E{}_{} {:.2} Tf {x:.2} {y:.2} Td",
                    (c >> 16) as f32 / 255.,
                    ((c >> 8) & 255) as f32 / 255.,
                    (c & 255) as f32 / 255.,
                    s.face,
                    u8::from(s.bold),
                    s.size
                )?;
            }
            glyph_text(&mut self.page.stream, run, s);
            if s.underline {
                writeln!(self.page.stream, "{x:.2} {:.2} {w:.2} 0.7 re f", y - 1.6)?
            }
            if s.strike {
                writeln!(self.page.stream, "{x:.2} {:.2} {w:.2} 0.7 re f", y + s.size * 0.32)?
            }
            x += w;
        }
        Ok(())
    }
    fn paragraph(&mut self, n: Node) -> Result<()> {
        let base = Style::default().child(n);
        let mut line = Line::new();
        let mut used = 0.;
        for child in n.descendants().skip(1) {
            if child.has_tag_name("br") {
                self.line(&line, base, false)?;
                line.clear();
                used = 0.;
                continue;
            }
            if !child.is_text() {
                continue;
            }
            let mut s = base;
            let parents: Vec<_> = child
                .ancestors()
                .skip(1)
                .take_while(|p| *p != n)
                .take(32)
                .collect();
            for p in parents.into_iter().rev() {
                s = s.child(p);
                if p.has_tag_name("a") {
                    if let Some(href) = p.attribute("href") {
                        if crate::editor::valid_link(href) && !href.starts_with('#') {
                            self.links.push(href.to_owned());
                            s.link = self.links.len().min(u16::MAX as usize) as u16;
                            s.underline = true;
                            s.color = 0x245ce5;
                        }
                    }
                }
                if p.has_tag_name("ins") {
                    s.color = 0x148246;
                    s.underline = true;
                }
                if p.has_tag_name("del") {
                    s.color = 0xc34030;
                    s.strike = true;
                }
            }
            let text = child
                .text()
                .unwrap_or("")
                .replace('☑', "[x]")
                .replace('☐', "[ ]")
                .replace('\t', "    ");
            for b in text.chars() {
                if used + s.advance(b) > self.width() {
                    let last = line
                        .iter()
                        .rposition(|c| c.0 == ' ')
                        .map_or(line.len(), |i| i + 1);
                    self.line(&line[..last], base, true)?;
                    line.drain(..last);
                    used = line.iter().map(|(b, s)| s.advance(*b)).sum();
                }
                line.push((b, s));
                used += s.advance(b);
            }
        }
        if !line.is_empty() || !n.has_children() {
            self.line(&line, base, false)?
        }
        self.y -= 2.;
        Ok(())
    }
    fn table(&mut self, n: Node) -> Result<()> {
        for row in n.descendants().filter(|x| x.has_tag_name("tr")) {
            let cells: Vec<_> = row
                .children()
                .filter(|x| x.has_tag_name("td") || x.has_tag_name("th"))
                .take(41)
                .collect();
            if cells.is_empty() {
                continue;
            }
            ensure!(cells.len() <= 40, "Tabla demasiado ancha para PDF");
            let spans: Vec<usize> = cells
                .iter()
                .map(|cell| {
                    cell.attribute("colspan")
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(1)
                        .clamp(1, 12)
                })
                .collect();
            let total_span: usize = spans.iter().sum();
            let unit = self.width() / total_span as f32;
            let style = Style {
                size: 10.,
                ..Default::default()
            };
            self.fonts_used.insert((style.face, style.bold));
            for cell in &cells {
                self.font_chars
                    .entry((style.face, style.bold))
                    .or_default()
                    .extend(
                        cell.descendants()
                            .filter(|x| x.is_text())
                            .flat_map(|x| x.text().unwrap_or("").chars()),
                    );
            }
            let cols: Vec<_> = cells
                .iter()
                .zip(&spans)
                .map(|(cell, span)| {
                    let col = unit * *span as f32;
                    let mut lines = vec![Vec::<char>::new()];
                    let mut len = 0.;
                    for b in cell
                        .descendants()
                        .filter(|x| x.is_text())
                        .flat_map(|x| x.text().unwrap_or("").chars())
                    {
                        let advance = style.advance(b);
                        if len + advance > col - 8. || b == '\n' {
                            lines.push(Vec::new());
                            len = 0.;
                        }
                        if b != '\n' {
                            lines.last_mut().unwrap().push(b);
                            len += advance;
                        }
                    }
                    lines
                })
                .collect();
            let count = cols.iter().map(Vec::len).max().unwrap_or(1);
            for a in (0..count).step_by(50) {
                let end = (a + 50).min(count);
                let h = (end - a) as f32 * 14. + 10.;
                let y = self.space(h)?;
                let mut x = self.left();
                for (c, span) in cols.iter().zip(&spans) {
                    let col = unit * *span as f32;
                    writeln!(
                        self.page.stream,
                        ".68 .74 .84 RG .6 w {x:.2} {y:.2} {col:.2} {h:.2} re S"
                    )?;
                    for (j, text) in c.iter().take(end).skip(a).enumerate() {
                        write!(
                            self.page.stream,
                            ".09 .14 .24 rg BT 0 Tw /E0_0 10 Tf {:.2} {:.2} Td ",
                            x + 4.,
                            y + h - 15. - 14. * j as f32
                        )?;
                        let run: Vec<(char, Style)> =
                            text.iter().map(|ch| (*ch, style)).collect();
                        glyph_text(&mut self.page.stream, &run, style);
                    }
                    x += col;
                }
            }
        }
        self.y -= 8.;
        Ok(())
    }
    fn picture(&mut self, n: Node) -> Result<()> {
        let src = n.attribute("src").unwrap_or("");
        let Some(data) = src
            .strip_prefix("data:image/png;base64,")
            .or_else(|| src.strip_prefix("data:image/jpeg;base64,"))
        else {
            return Ok(());
        };
        let raw = STANDARD.decode(data)?;
        let (w, h) = image::ImageReader::new(std::io::Cursor::new(&raw))
            .with_guessed_format()?
            .into_dimensions()?;
        ensure!(
            w > 0 && h > 0 && w as u64 * h as u64 <= 24_000_000,
            "Imagen demasiado grande para PDF"
        );
        let mut image = image::load_from_memory(&raw)?;
        if let Some(crop) = n.attribute("data-crop") {
            let values: Vec<f32> = crop
                .split(',')
                .map(|value| value.parse::<f32>().unwrap_or(0.).clamp(0., 45.))
                .collect();
            if values.len() == 4 {
                let x = (w as f32 * values[0] / 100.) as u32;
                let y = (h as f32 * values[1] / 100.) as u32;
                let crop_w = ((w as f32 * (100. - values[0] - values[2]) / 100.) as u32).max(1);
                let crop_h = ((h as f32 * (100. - values[1] - values[3]) / 100.) as u32).max(1);
                image = image.crop_imm(x, y, crop_w.min(w - x), crop_h.min(h - y));
            }
        }
        let (w, h) = (image.width(), image.height());
        let mut rgba = image.into_rgba8();
        for p in rgba.pixels_mut() {
            let a = u16::from(p[3]);
            for c in &mut p.0[..3] {
                *c = (255 - (255 - u16::from(*c)) * a / 255) as u8;
            }
        }
        let mut data = Vec::new();
        let rgb = image::DynamicImage::ImageRgba8(rgba).into_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 92).encode_image(&rgb)?;
        self.bytes += data.len();
        ensure!(
            self.bytes <= 96_000_000,
            "El total de imágenes supera el límite PDF"
        );
        let scale = n
            .attribute("width")
            .and_then(|s| s.parse::<u32>().ok())
            .map_or(self.width(), |p| 0.75 * p as f32)
            .clamp(1., self.width());
        let scale = (scale / w as f32).min((self.top() - self.bottom()) / h as f32);
        let (dw, dh) = (scale * w as f32, scale * h as f32);
        let y = self.space(dh)?;
        let id = self.pictures.len();
        self.page.images.push(id);
        self.pictures.push(Picture { data, w, h });
        writeln!(
            self.page.stream,
            "q {dw:.2} 0 0 {dh:.2} {:.2} {y:.2} cm /I{id} Do Q",
            self.left() + (self.width() - dw) * 0.5
        )?;
        self.y -= 8.;
        if let Some(caption) = n.attribute("data-caption").filter(|value| !value.is_empty()) {
            let style = Style {
                size: 10.,
                align: 0.5,
                color: 0x5a6a86,
                ..Default::default()
            };
            let line: Vec<(char, Style)> = caption.chars().map(|ch| (ch, style)).collect();
            self.line(&line, style, false)?;
        }
        Ok(())
    }
    fn finish(mut self) -> Result<Vec<u8>> {
        self.page.setup = self.setup.clone();
        self.pages.push(std::mem::take(&mut self.page));
        let count = self.pages.len();
        if self.fonts_used.is_empty() {
            self.fonts_used.insert((0, false));
        }
        let variants: Vec<(usize, bool)> = self.fonts_used.iter().copied().collect();
        let first_font = 4usize;
        let first_image = first_font + variants.len() * 5;
        let first_page = first_image + self.pictures.len();
        let first_annot = first_page + count * 2;
        let annot_counts: Vec<usize> = self.pages.iter().map(|page| page.links.len()).collect();
        let mut pdf = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets = vec![];
        object(&mut pdf, &mut offsets)?;
        writeln!(pdf, "<< /Type /Catalog /Pages 2 0 R >>\nendobj")?;
        object(&mut pdf, &mut offsets)?;
        write!(pdf, "<< /Type /Pages /Count {count} /Kids [")?;
        for i in 0..count {
            write!(pdf, "{} 0 R ", first_page + 2 * i)?;
        }
        writeln!(pdf, "] >>\nendobj")?;
        object(&mut pdf, &mut offsets)?;
        writeln!(
            pdf,
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>\nendobj"
        )?;
        for (index, (face, bold)) in variants.iter().enumerate() {
            let base = first_font + index * 5;
            let item = crate::fonts::face(*face);
            let name = format!(
                "{}{}",
                item.name.replace(' ', ""),
                if *bold { "-Bold" } else { "" }
            );
            let font = ttf(*face, *bold);
            // Type0
            object(&mut pdf, &mut offsets)?;
            writeln!(
                pdf,
                "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >>\nendobj",
                base + 1,
                base + 4
            )?;
            // CIDFontType2
            object(&mut pdf, &mut offsets)?;
            write!(
                pdf,
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {} 0 R /DW 1000 /W [0 [",
                base + 2
            )?;
            if let Some(font) = &font {
                for glyph in 0..font.glyphs {
                    write!(pdf, "{} ", font.advance(glyph).round() as i64)?;
                }
            }
            writeln!(pdf, "]] >>\nendobj")?;
            // Descriptor
            object(&mut pdf, &mut offsets)?;
            let (ascent, descent) = font
                .as_ref()
                .map(|font| {
                    (
                        (font.ascent as f32 * 1000. / font.units.max(1.)).round() as i64,
                        (font.descent as f32 * 1000. / font.units.max(1.)).round() as i64,
                    )
                })
                .unwrap_or((800, -200));
            writeln!(
                pdf,
                "<< /Type /FontDescriptor /FontName /{name} /Flags 32 /FontBBox [-100 {descent} 1200 {ascent}] /Ascent {ascent} /Descent {descent} /CapHeight 700 /StemV 80 /ItalicAngle 0 /FontFile2 {} 0 R >>\nendobj",
                base + 3
            )?;
            // FontFile2
            object(&mut pdf, &mut offsets)?;
            let data = if *bold { item.bold } else { item.regular };
            writeln!(
                pdf,
                "<< /Length {} /Length1 {} >>\nstream",
                data.len(),
                data.len()
            )?;
            pdf.extend_from_slice(data);
            writeln!(pdf, "\nendstream\nendobj")?;
            // ToUnicode
            object(&mut pdf, &mut offsets)?;
            let mut cmap = String::from(
                "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
            );
            if let Some(font) = &font {
                let chars: Vec<char> = self
                    .font_chars
                    .get(&(*face, *bold))
                    .map(|set| set.iter().copied().collect())
                    .unwrap_or_default();
                for chunk in chars.chunks(100) {
                    cmap.push_str(&format!("{} beginbfchar\n", chunk.len()));
                    for ch in chunk {
                        let glyph = font.glyph(*ch);
                        let mut utf16 = [0u16; 2];
                        let encoded = ch.encode_utf16(&mut utf16);
                        let hex: String =
                            encoded.iter().map(|unit| format!("{unit:04X}")).collect();
                        cmap.push_str(&format!("<{glyph:04X}> <{hex}>\n"));
                    }
                    cmap.push_str("endbfchar\n");
                }
            }
            cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
            writeln!(pdf, "<< /Length {} >>\nstream", cmap.len())?;
            pdf.extend_from_slice(cmap.as_bytes());
            writeln!(pdf, "endstream\nendobj")?;
        }
        for pic in self.pictures {
            object(&mut pdf, &mut offsets)?;
            writeln!(
                pdf,
                "<< /Type /XObject /Subtype /Image /ColorSpace /DeviceRGB /BitsPerComponent 8 /Width {} /Height {} /Filter /DCTDecode /Length {} >>\nstream",
                pic.w,
                pic.h,
                pic.data.len()
            )?;
            pdf.extend_from_slice(&pic.data);
            writeln!(pdf, "\nendstream\nendobj")?;
        }
        let mut annot_cursor = first_annot;
        let mut all_links: Vec<(f32, f32, f32, f32, String)> = Vec::new();
        for (i, mut page) in self.pages.into_iter().enumerate() {
            let (width_mm, height_mm) = page.setup.dimensions_mm();
            let (page_w, page_h) = (width_mm * 72. / 25.4, height_mm * 72. / 25.4);
            let margin = page.setup.margin_mm * 72. / 25.4;
            let (header, footer) = page.setup.page_label(i, count, "");
            let draw_label = |stream: &mut Vec<u8>, text: &str, y: f32| -> Result<()> {
                if text.is_empty() {
                    return Ok(());
                }
                let width: f32 = text
                    .chars()
                    .map(|ch| width(winansi(ch)) as f32 * 9. / 1000.)
                    .sum();
                write!(
                    stream,
                    "BT 0 Tw /F0 9 Tf 0.4 g {:.2} {y:.2} Td ",
                    (page_w - width) / 2.
                )?;
                literal(stream, text.chars().map(winansi));
                Ok(())
            };
            draw_label(&mut page.stream, &header, page_h - margin / 2.)?;
            draw_label(&mut page.stream, &footer, margin / 2.)?;
            object(&mut pdf, &mut offsets)?;
            write!(
                pdf,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_w:.2} {page_h:.2}] /Resources << /Font << /F0 3 0 R "
            )?;
            for (index, (face, bold)) in variants.iter().enumerate() {
                write!(
                    pdf,
                    "/E{}_{} {} 0 R ",
                    face,
                    u8::from(*bold),
                    first_font + index * 5
                )?;
            }
            write!(pdf, ">> /XObject << ")?;
            for image in &page.images {
                write!(pdf, "/I{image} {} 0 R ", first_image + image)?;
            }
            write!(pdf, ">> >> /Contents {} 0 R ", first_page + 2 * i + 1)?;
            if !page.links.is_empty() {
                write!(pdf, "/Annots [")?;
                for _ in &page.links {
                    write!(pdf, "{annot_cursor} 0 R ")?;
                    annot_cursor += 1;
                }
                write!(pdf, "] ")?;
            }
            writeln!(pdf, ">>\nendobj")?;
            object(&mut pdf, &mut offsets)?;
            writeln!(pdf, "<< /Length {} >>\nstream", page.stream.len())?;
            pdf.extend_from_slice(&page.stream);
            writeln!(pdf, "endstream\nendobj")?;
            let _ = annot_counts[i];
            all_links.extend(page.links.iter().cloned());
        }
        for (x1, y1, x2, y2, href) in all_links {
            object(&mut pdf, &mut offsets)?;
            let escaped = href.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)");
            writeln!(
                pdf,
                "<< /Type /Annot /Subtype /Link /Rect [{x1:.2} {y1:.2} {x2:.2} {y2:.2}] /Border [0 0 0] /A << /S /URI /URI ({escaped}) >> >>\nendobj"
            )?;
        }
        let xref = pdf.len();
        let size = offsets.len() + 1;
        writeln!(pdf, "xref\n0 {size}\n0000000000 65535 f ")?;
        for offset in offsets {
            writeln!(pdf, "{offset:010} 00000 n ")?;
        }
        writeln!(
            pdf,
            "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
        )?;
        Ok(pdf)
    }
}
fn walk(book: &mut Book, n: Node) -> Result<()> {
    match n.tag_name().name() {
        "img" => book.picture(n),
        "table" => book.table(n),
        "hr" if n.attribute("data-brisa-section").is_some() => {
            let encoded = n.attribute("data-brisa-section").unwrap_or_default();
            if let Ok(bytes) = STANDARD.decode(encoded) {
                if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    // La página actual conserva la configuración anterior;
                    // la nueva se aplica desde la siguiente.
                    book.new_page();
                    book.setup = crate::canvas::PageSetup::from_json_public(&value);
                    book.page.setup = book.setup.clone();
                    book.y = book.top();
                    return Ok(());
                }
            }
            book.new_page();
            Ok(())
        }
        "hr" if n
            .attribute("style")
            .is_some_and(|style| style.contains("page-break")) =>
        {
            book.new_page();
            ensure!(book.pages.len() < 5000, "El PDF supera las 5000 páginas.");
            Ok(())
        }
        "hr" => {
            let y = book.space(12.)?;
            writeln!(
                book.page.stream,
                ".7 G {:.2} {y:.2} m {:.2} {y:.2} l S",
                book.left(),
                book.left() + book.width()
            )?;
            Ok(())
        }
        "nav" | "section" | "div" | "blockquote" | "ul" | "ol" => {
            for child in n.children().filter(|child| child.is_element()) {
                walk(book, child)?;
            }
            Ok(())
        }
        _ => book.paragraph(n),
    }
}

pub fn rich(html: &str) -> Result<Vec<u8>> {
    ensure!(
        html.len() <= 16_000_000,
        "Documento demasiado extenso para PDF."
    );
    let mut setup = crate::canvas::PageSetup::default();
    if let Some(rest) = html.split("<!--brisa-page:").nth(1) {
        if let Some((encoded, _)) = rest.split_once("-->") {
            if let Ok(bytes) = STANDARD.decode(encoded.trim()) {
                if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    setup = crate::canvas::PageSetup::from_json_public(&value);
                }
            }
        }
    }
    let without_comments = regex::Regex::new(r"(?s)<!--.*?-->")
        .unwrap()
        .replace_all(html, "");
    let xml = format!(
        "<root>{}</root>",
        without_comments
            .replace("<br>", "<br/>")
            .replace("<hr>", "<hr/>")
            .replace("page-break-after: always;\">", "page-break-after: always;\"/>")
            .replace("&nbsp;", "&#160;")
    );
    let doc = roxmltree::Document::parse_with_options(
        &xml,
        roxmltree::ParsingOptions {
            nodes_limit: 400_000,
            ..Default::default()
        },
    )?;
    let mut book = Book {
        pages: vec![],
        page: Page {
            setup: setup.clone(),
            ..Default::default()
        },
        y: 0.,
        pictures: vec![],
        bytes: 0,
        setup,
        links: vec![],
        fonts_used: Default::default(),
        font_chars: Default::default(),
    };
    book.y = book.top();
    for n in doc.root_element().children().filter(|x| x.is_element()) {
        walk(&mut book, n)?;
    }
    book.finish()
}

#[test]
fn exportacion_paginada() -> Result<()> {
    let pdf = rich(&"<p>España (sí) \\ 5 €</p>".repeat(46))?;
    assert!(pdf.windows(8).any(|s| s == b"/Count 2"));
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/FontFile2"));
    assert!(text.contains("/ToUnicode"));
    assert!(text.contains("beginbfchar"));
    Ok(())
}
#[test]
fn salto_de_pagina_en_pdf() -> Result<()> {
    let pdf = rich(
        "<p>Primera</p><hr style=\"page-break-after: always;\"><p>Segunda</p>",
    )?;
    assert!(pdf.windows(8).any(|s| s == b"/Count 2"));
    Ok(())
}
#[test]
fn exportacion_enriquecida() -> Result<()> {
    let img = STANDARD.encode(include_bytes!("../assets/brisa.png"));
    let pdf = rich(&format!(
        r#"<!--brisa-document-1--><h1>Brisa</h1><!--brisa-block--><p><strong>Texto</strong></p><table><tr><td>A</td><td>B</td></tr></table><p data-task="1">☑ Hecho</p><img width="220" src="data:image/png;base64,{img}"/>"#
    ))?;
    let check = String::from_utf8_lossy(&pdf);
    for fragment in [
        "/E0_1 24.00 Tf",
        "/FontFile2",
        "/ToUnicode",
        "/I0 Do",
        "/Subtype /Image",
    ] {
        assert!(check.contains(fragment), "{fragment}")
    }
    Ok(())
}
