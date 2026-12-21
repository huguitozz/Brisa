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
#[derive(Clone)]
enum Block {
    Text(Text),
    Table(Vec<Vec<String>>),
    Task(bool, String),
    PageBreak,
    Picture {
        data: Arc<str>,
        width: u32,
        x: f32,
        y: f32,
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
                        out.push_str(&format!("<td>{}</td>", escape(cell)))
                    }
                    out.push_str("</tr>")
                }
                out + "</table>"
            }
            Self::PageBreak => "<hr style=\"page-break-after: always;\">".to_string(),
            Self::Picture {
                data, width, x, y, ..
            } => {
                let mut out = format!(r#"<img width="{width}""#);
                let x = x.round() as i32;
                let y = y.round() as i32;
                if x != 0 || y != 0 {
                    out.push_str(&format!(r#" data-x="{x}" data-y="{y}""#));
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
                .map(|r| r.join("\t"))
                .collect::<Vec<_>>()
                .join("\n"),
            Self::PageBreak => "\u{c}".into(),
            Self::Picture { .. } => "[Imagen]".into(),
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
        (
            Block::Picture {
                data: ad,
                width: aw,
                x: ax,
                y: ay,
                ..
            },
            Block::Picture {
                data: bd,
                width: bw,
                x: bx,
                y: by,
                ..
            },
        ) => Arc::ptr_eq(ad, bd) && aw == bw && ax == bx && ay == by,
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
    suggestions: HashMap<(Lang, String), Vec<String>>,
}
impl Editor {
    pub fn new(html: &str) -> Self {
        let mut blocks = vec![];
        let special = Regex::new(r#"(?s)<table>.*?</table>|<img\b[^>]*\bwidth="[0-9]+"[^>]*\bsrc="data:image/(?:jpeg|png);base64,[A-Za-z0-9+/=]+"[^>]*/>|<p data-task="[01]">[☑☐] [^<]*</p>|<hr[^>]*page-break-after[^>]*>"#).unwrap();
        let attrs = Regex::new(r#"([a-z-]+)="([^"]*)""#).unwrap();
        let cell = Regex::new(r"(?s)<td>([^<]*)</td>").unwrap();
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
        for fragment in body.split(SEP) {
            let mut pos = 0;
            for m in special.find_iter(fragment) {
                if blocks.len() >= 1024 {
                    break;
                }
                let raw = m.as_str();
                let block = if raw.starts_with("<table>") {
                    let rows: Vec<Vec<_>> = raw
                        .split("</tr>")
                        .map(|r| {
                            cell.captures_iter(r)
                                .map(|c| decode(&c[1]))
                                .collect::<Vec<_>>()
                        })
                        .filter(|r| !r.is_empty())
                        .collect();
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
                    for a in attrs.captures_iter(raw) {
                        let value = &a[2];
                        match &a[1] {
                            "src" => data = value.into(),
                            "width" => {
                                width = value.parse::<u32>().unwrap_or(420).clamp(40, 700)
                            }
                            "data-x" => x = value.parse::<f32>().unwrap_or(0.),
                            "data-y" => y = value.parse::<f32>().unwrap_or(0.),
                            _ => (),
                        }
                    }
                    Block::Picture {
                        data: Arc::from(data),
                        width,
                        x,
                        y,
                        texture: None,
                        failed: images > 24,
                    }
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
        let mut ed = Self {
            blocks,
            active,
            cols: 3,
            rows: 3,
            margin: 56,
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
            suggestions: HashMap::new(),
        };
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
    fn encode(&self, safe: bool) -> String {
        if safe && self.blocks.len() == 1 {
            return self.blocks[0].html(safe);
        }
        let mut out = String::from(MARKER);
        if !safe {
            out.push_str(&format!(
                "<!--brisa-lang:lang={};spell={};ignore={}-->",
                self.lang.code(),
                self.spell_on as u8,
                self.ignored.iter().cloned().collect::<Vec<_>>().join(",")
            ));
        }
        for (i, b) in self.blocks.iter().enumerate() {
            if i > 0 || !safe {
                out.push_str(SEP)
            }
            out.push_str(&b.html(safe))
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
        let page_w = (available - 12.).clamp(180., PAGE_WIDTH * self.zoom);
        let page_h = page_w * PAGE_RATIO;
        let margin = self.margin as f32;
        (
            page_w,
            page_h,
            (page_w - 2. * margin).max(100.),
            (page_h - 2. * margin - 26.).max(120.),
        )
    }
    fn block_height(&mut self, ui: &Ui, index: usize, content_w: f32) -> f32 {
        let active = self.active;
        match &mut self.blocks[index] {
            Block::Text(text) => text.height(ui, content_w) + 6.,
            Block::Task(..) => 34.,
            Block::PageBreak => 30.,
            Block::Table(rows) => {
                rows.len() as f32 * 31. + if active == index { 38. } else { 6. }
            }
            Block::Picture {
                width,
                y,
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
                };
                display_h + 14. + y.max(0.) + if active == index { 36. } else { 0. }
            }
        }
    }
    /// Reparte los bloques en páginas A4. Un salto manual cierra la página.
    fn paginate(&mut self, ui: &Ui, content_w: f32, content_h: f32) -> (Vec<Vec<usize>>, Vec<f32>) {
        let heights: Vec<f32> = (0..self.blocks.len())
            .map(|i| self.block_height(ui, i, content_w))
            .collect();
        let mut pages: Vec<Vec<usize>> = vec![Vec::new()];
        let mut used = 0.;
        for (i, height) in heights.iter().enumerate() {
            if matches!(self.blocks[i], Block::PageBreak) {
                pages.last_mut().unwrap().push(i);
                pages.push(Vec::new());
                used = 0.;
                continue;
            }
            if used > 0. && used + height > content_h {
                pages.push(Vec::new());
                used = 0.;
            }
            pages.last_mut().unwrap().push(i);
            used += height;
        }
        if pages.len() > 1 && pages.last().is_some_and(|page| page.is_empty()) {
            pages.pop();
        }
        (pages, heights)
    }
    /// Parte los bloques de texto que no caben en lo que queda de página,
    /// por el límite de párrafo o frase más cercano, para que el documento
    /// fluya de página en página como en un procesador de textos. No cuenta
    /// como edición del usuario: el contenido no cambia.
    fn reflow(&mut self, ui: &Ui, content_w: f32, content_h: f32) {
        for _ in 0..64 {
            let mut remaining = content_h;
            let mut candidate = None;
            for i in 0..self.blocks.len() {
                if matches!(self.blocks[i], Block::PageBreak) {
                    remaining = content_h;
                    continue;
                }
                let height = self.block_height(ui, i, content_w);
                if height > remaining + 4. {
                    let is_text = matches!(self.blocks[i], Block::Text(_));
                    if is_text && height > content_h * 0.4 && remaining > content_h * 0.2 {
                        // Parte el bloque para llenar lo que queda de página.
                        candidate = Some((i, height, remaining));
                        break;
                    }
                    if is_text && height > content_h {
                        candidate = Some((i, height, content_h));
                        break;
                    }
                    // Cabe en una página nueva (o es un bloque no textual más
                    // alto que una página, que desborda su hoja): pasa entero.
                    remaining = (content_h - height).max(0.);
                    continue;
                }
                remaining -= height;
            }
            let Some((index, height, remaining)) = candidate else {
                return;
            };
            let Block::Text(text) = &mut self.blocks[index] else {
                return;
            };
            let chars: Vec<char> = text.text().chars().collect();
            if chars.len() < 120 {
                return;
            }
            let target = (chars.len() as f32 * (remaining / height).clamp(0.12, 0.92)) as usize;
            let window = (chars.len() / 4).max(40);
            let from = target.saturating_sub(window);
            let to = (target + window).min(chars.len());
            let boundary = |pred: &dyn Fn(&[char], usize) -> Option<usize>| {
                (from..to)
                    .filter_map(|i| pred(&chars, i))
                    .min_by_key(|at| at.abs_diff(target))
            };
            let at = boundary(&|chars, i| (chars[i] == '\n').then_some(i + 1))
                .or_else(|| {
                    boundary(&|chars, i| {
                        (chars[i] == '.' && chars.get(i + 1) == Some(&' ')).then_some(i + 2)
                    })
                })
                .or_else(|| boundary(&|chars, i| (chars[i] == ' ').then_some(i + 1)));
            let Some(at) = at.filter(|at| *at >= 40 && *at + 40 <= chars.len()) else {
                return;
            };
            let cursor_in_tail = text.selection().start >= at;
            let Some(tail) = text.split_at(at) else {
                return;
            };
            self.blocks.insert(index + 1, Block::Text(tail));
            if self.active > index {
                self.active += 1;
            } else if self.active == index && cursor_in_tail {
                self.active = index + 1;
                self.focus = Some(index + 1);
            }
            if let Some((removed, _)) = &mut self.removed {
                if *removed > index {
                    *removed += 1;
                }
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
                for (_, word) in text.misspellings(self.lang, &self.ignored) {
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
    pub fn show(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        let down = ui.input(|i| i.pointer.any_down());
        if down && !self.pointer_down {
            self.gesture_recorded = false;
        }
        self.pointer_down = down;
        let before = self.blocks.clone();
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
                    ui.label(RichText::new("Insertar").strong().color(look::accent()));
                    if ui
                        .button("Texto")
                        .on_hover_text("Nuevo bloque de texto")
                        .clicked()
                    {
                        self.insert(Block::Text(Text::new("")));
                        changed = true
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
                                vec![String::new(); self.cols];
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
                        self.warning.clear();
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
                        changed = true
                    }
                    if ui
                        .button("Salto de página")
                        .on_hover_text("Lo siguiente empieza en una página nueva")
                        .clicked()
                    {
                        self.insert(Block::PageBreak);
                        changed = true
                    }
                    ui.separator();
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
                        self.spell_open = !self.spell_open;
                    }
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
                    ui.menu_button("Márgenes", |ui| {
                        for (m, label) in [(24, "Estrechos"), (56, "Normales"), (84, "Amplios")] {
                            if ui.selectable_value(&mut self.margin, m, label).clicked() {
                                ui.close_menu()
                            }
                        }
                    })
                    .response
                    .on_hover_text("Márgenes de la vista");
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
                    ui.small(format!(
                        "{} palabras  ·  {} caracteres  ·  {} {}  ·  ~{} min de lectura",
                        self.words,
                        self.chars,
                        self.page_count,
                        if self.page_count == 1 {
                            "página"
                        } else {
                            "páginas"
                        },
                        (self.words / 200).max(1)
                    ));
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
        }
        ui.add_space(6.);
        let mut action = None;
        // Páginas A4: se parte el texto que no cabe y cada hoja se dibuja
        // separada, con su número al pie, igual que saldrá al exportar.
        let (page_w, page_h, content_w, content_h) =
            self.page_geometry(ui.available_width());
        self.reflow(ui, content_w, content_h);
        let (pages, heights) = self.paginate(ui, content_w, content_h);
        if self.page_count != pages.len() {
            self.page_count = pages.len();
            ui.ctx().request_repaint();
        }
        let count = self.blocks.len();
        let margin = self.margin;
        let spell = self
            .spell_on
            .then(|| (self.lang, self.ignored.clone()));
        egui::ScrollArea::vertical()
            .id_salt("doc-canvas")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    for (page_index, page) in pages.iter().enumerate() {
                        if page_index > 0 {
                            ui.add_space(18.);
                        }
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
                                                                        String::new();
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
                                                                        row.push(String::new())
                                                                    }
                                                                    changed = true;
                                                                }
                                                                if rows.len() > 1
                                                                    && rows
                                                                        .last()
                                                                        .unwrap()
                                                                        .iter()
                                                                        .all(String::is_empty)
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
                                                                        for cell in row {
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
                                                                                        TextEdit::singleline(cell)
                                                                                            .frame(false)
                                                                                            .desired_width(w),
                                                                                    );
                                                                                    changed |= edit.changed();
                                                                                    active |= edit.has_focus();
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
                                                            let display = size * factor;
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
                                                                    egui::pos2(0., 0.),
                                                                    egui::pos2(1., 1.),
                                                                ),
                                                                egui::Color32::WHITE,
                                                            );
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
                                        ui.vertical_centered(|ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "Página {} de {}",
                                                    page_index + 1,
                                                    pages.len()
                                                ))
                                                .small()
                                                .color(look::muted()),
                                            );
                                        });
                                    },
                                );
                            });
                    }
                    ui.add_space(24.);
                });
            });
        let _ = page_w;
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
                let (_, _, content_w, content_h) = doc.page_geometry(1000.);
                doc.reflow(ui, content_w, content_h);
                let (pages, _) = doc.paginate(ui, content_w, content_h);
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
