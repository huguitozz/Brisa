//! PDF A4 con tipos estándar WinAnsi, tablas e imágenes locales.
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
const LEFT: f32 = 60.;
const WIDTH: f32 = 475.;
const TOP: f32 = 784.;
const HEIGHT: f32 = 720.;

#[derive(Clone, Copy, PartialEq)]
struct Style {
    font: usize,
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
            "strong" | "b" => self.font |= 1,
            "em" | "i" => self.font |= 2,
            "u" => self.underline = true,
            "s" | "del" => self.strike = true,
            "mark" => self.mark = true,
            "sup" | "sub" => {
                self.shift = self.size * if n.has_tag_name("sup") { 0.35 } else { -0.18 };
                self.size *= 0.72;
            }
            h @ ("h1" | "h2" | "h3" | "h4" | "h5" | "h6") => {
                self.font |= 1;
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
                "font-weight" if matches!(v.as_str(), "bold" | "700") => self.font |= 1,
                "font-weight" if v == "normal" => self.font &= !1,
                "font-style" if v == "italic" => self.font |= 2,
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
    fn advance(self, b: u8) -> f32 {
        if self.font >= 8 {
            0.6 * self.size
        } else {
            let w = width(b) as f32;
            self.size * (if self.font & 1 != 0 { w * 1.08 } else { w }) / 1000.
        }
    }
}

#[derive(Default)]
struct Page {
    stream: Vec<u8>,
    images: Vec<usize>,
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

type Line = Vec<(u8, Style)>;
impl Book {
    fn space(&mut self, h: f32) -> Result<f32> {
        if self.y - h < TOP - HEIGHT {
            self.pages.push(std::mem::take(&mut self.page));
            self.y = TOP;
            ensure!(self.pages.len() < 5000, "El PDF supera las 5000 páginas.");
        }
        self.y -= h;
        Ok(self.y)
    }
    fn line(&mut self, line: &[(u8, Style)], base: Style, wrapped: bool) -> Result<()> {
        let h = line.iter().map(|(_, s)| s.size * s.spacing).fold(
            if line.is_empty() {
                base.size * base.spacing
            } else {
                0.
            },
            f32::max,
        );
        let y = self.space(h)? + h * 0.2;
        let extra = WIDTH - line.iter().map(|(b, s)| s.advance(*b)).sum::<f32>();
        let mut x = LEFT + base.align * extra;
        let spaces = line.iter().filter(|x| x.0 == b' ').count();
        let stretch = if wrapped && base.justify && spaces > 0 {
            extra / spaces as f32
        } else {
            0.
        };
        let o = &mut self.page.stream;
        for run in line.chunk_by(|a, b| a.1 == b.1) {
            let s = run[0].1;
            let y = y + s.shift;
            let w: f32 = run
                .iter()
                .map(|(b, _)| s.advance(*b) + if *b == b' ' { stretch } else { 0. })
                .sum();
            if s.mark {
                writeln!(
                    o,
                    "1 .94 .6 rg {x:.2} {:.2} {w:.2} {:.2} re f",
                    y - s.size * 0.2,
                    s.size * 1.1
                )?;
            }
            let c = s.color;
            writeln!(
                o,
                "{:.3} {:.3} {:.3} rg BT {stretch:.2} Tw /F{} {:.2} Tf {x:.2} {y:.2} Td",
                (c >> 16) as f32 / 255.,
                ((c >> 8) & 255) as f32 / 255.,
                (c & 255) as f32 / 255.,
                s.font,
                s.size
            )?;
            literal(o, run.iter().map(|x| x.0));
            if s.underline {
                writeln!(o, "{x:.2} {:.2} {w:.2} 0.7 re f", y - 1.6)?
            }
            if s.strike {
                writeln!(o, "{x:.2} {:.2} {w:.2} 0.7 re f", y + s.size * 0.32)?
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
            }
            let text = child
                .text()
                .unwrap_or("")
                .replace('☑', "[x]")
                .replace('☐', "[ ]")
                .replace('\t', "    ");
            for b in text.chars().map(winansi) {
                if used + s.advance(b) > WIDTH {
                    let last = line
                        .iter()
                        .rposition(|c| c.0 == b' ')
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
            let col = WIDTH / cells.len() as f32;
            let cols: Vec<_> = cells
                .iter()
                .map(|cell| {
                    let mut lines = vec![Vec::<u8>::new()];
                    let mut len = 0.;
                    for b in cell
                        .descendants()
                        .filter(|x| x.is_text())
                        .flat_map(|x| x.text().unwrap_or("").chars())
                    {
                        let advance = width(winansi(b)) as f32 / 100.;
                        if len + advance > col - 8. || b == '\n' {
                            lines.push(Vec::new());
                            len = 0.;
                        }
                        if b != '\n' {
                            lines.last_mut().unwrap().push(winansi(b));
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
                let o = &mut self.page.stream;
                for (i, c) in cols.iter().enumerate() {
                    let x = LEFT + i as f32 * col;
                    writeln!(o, ".68 .74 .84 RG .6 w {x:.2} {y:.2} {col:.2} {h:.2} re S")?;
                    for (j, text) in c.iter().take(end).skip(a).enumerate() {
                        write!(
                            o,
                            ".09 .14 .24 rg BT 0 Tw /F0 10 Tf {:.2} {:.2} Td ",
                            x + 4.,
                            y + h - 15. - 14. * j as f32
                        )?;
                        literal(o, text.iter().copied());
                    }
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
        let mut rgba = image::load_from_memory(&raw)?.into_rgba8();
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
            .map_or(WIDTH, |p| 0.75 * p as f32)
            .clamp(1., WIDTH);
        let scale = (scale / w as f32).min(HEIGHT / h as f32);
        let (dw, dh) = (scale * w as f32, scale * h as f32);
        let y = self.space(dh)?;
        let id = self.pictures.len();
        self.page.images.push(id);
        self.pictures.push(Picture { data, w, h });
        writeln!(
            self.page.stream,
            "q {dw:.2} 0 0 {dh:.2} {:.2} {y:.2} cm /I{id} Do Q",
            LEFT + (WIDTH - dw) * 0.5
        )?;
        self.y -= 8.;
        Ok(())
    }
    fn finish(mut self) -> Result<Vec<u8>> {
        self.pages.push(self.page);
        let count = self.pages.len();
        let first_image = 3 + FONT_NAMES.len();
        let first_page = first_image + self.pictures.len();
        let mut pdf = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
        let mut offsets = vec![];
        object(&mut pdf, &mut offsets)?;
        writeln!(pdf, "<< /Type /Catalog /Pages 2 0 R >>\nendobj")?;
        object(&mut pdf, &mut offsets)?;
        write!(pdf, "<< /Type /Pages /Count {count} /Kids [")?;
        for i in 0..count {
            write!(pdf, "{} 0 R ", first_page + 2 * i)?
        }
        writeln!(pdf, "] >>\nendobj")?;
        for name in FONT_NAMES {
            object(&mut pdf, &mut offsets)?;
            writeln!(
                pdf,
                "<< /Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding >>\nendobj"
            )?;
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
        for (i, mut page) in self.pages.into_iter().enumerate() {
            object(&mut pdf, &mut offsets)?;
            write!(
                pdf,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << "
            )?;
            for f in 0..FONT_NAMES.len() {
                write!(pdf, "/F{f} {} 0 R ", 3 + f)?
            }
            write!(pdf, ">> /XObject << ")?;
            for image in page.images {
                write!(pdf, "/I{image} {} 0 R ", first_image + image)?
            }
            writeln!(
                pdf,
                ">> >> /Contents {} 0 R >>\nendobj",
                first_page + 2 * i + 1
            )?;
            writeln!(
                page.stream,
                "BT 0 Tw /F0 9 Tf 0.4 g 445 36 Td (P\\341gina {} de {count}) Tj ET",
                i + 1
            )?;
            object(&mut pdf, &mut offsets)?;
            writeln!(pdf, "<< /Length {} >>\nstream", page.stream.len())?;
            pdf.extend_from_slice(&page.stream);
            writeln!(pdf, "endstream\nendobj")?;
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

pub fn rich(html: &str) -> Result<Vec<u8>> {
    ensure!(
        html.len() <= 16_000_000,
        "Documento demasiado extenso para PDF."
    );
    let xml = format!(
        "<root>{}</root>",
        html.replace("<br>", "<br/>")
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
        page: Page::default(),
        y: TOP,
        pictures: vec![],
        bytes: 0,
    };
    for n in doc.root_element().children().filter(|x| x.is_element()) {
        match n.tag_name().name() {
            "img" => book.picture(n)?,
            "table" => book.table(n)?,
            "hr" if n.attribute("style").is_some_and(|s| s.contains("page-break")) => {
                book.pages.push(std::mem::take(&mut book.page));
                book.y = TOP;
                ensure!(book.pages.len() < 5000, "El PDF supera las 5000 páginas.");
            }
            "hr" => {
                let y = book.space(12.)?;
                writeln!(book.page.stream, ".7 G 60 {y:.2} m 535 {y:.2} l S")?;
            }
            _ => book.paragraph(n)?,
        }
    }
    book.finish()
}

#[test]
fn exportacion_paginada() -> Result<()> {
    let pdf = rich(&"<p>España (sí) \\ 5 €</p>".repeat(46))?;
    assert!(pdf.windows(8).any(|s| s == b"/Count 2"));
    let sample = b"Espa\xf1a \\(s\xed\\) \\\\ 5 \x80";
    assert!(pdf.windows(sample.len()).any(|s| s == sample));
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
        "/F1 24.00 Tf",
        "(Texto) Tj",
        "(A) Tj",
        "(B) Tj",
        "([x] Hecho) Tj",
        "/I0 Do",
        "/Subtype /Image",
    ] {
        assert!(check.contains(fragment), "{fragment}")
    }
    Ok(())
}
