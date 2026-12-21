use crate::look;
// Editor local. Los índices de estilos y selección cuentan caracteres Unicode.
use eframe::egui::{
    self, Color32, RichText, TextBuffer, TextEdit,
    text::{CCursor, CCursorRange, LayoutJob},
};
use regex::Regex;
use std::{
    cell::RefCell,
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct Style {
    flags: u8,
    size: u8,
    color: Color32,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            flags: 0,
            size: 17,
            color: INK,
        }
    }
}
impl Style {
    fn has(self, flag: u8) -> bool {
        self.flags & flag != 0
    }
    fn css(&mut self, key: &str, v: &str) {
        match key {
            "color" if v.len() == 7 && v.starts_with('#') => {
                if let Ok(rgb) = u32::from_str_radix(&v[1..], 16) {
                    self.color = Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
                }
            }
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
    fn wrap(self, s: &str) -> String {
        let mut t = html_escape::encode_text(s).into_owned();
        for (f, tag) in [(B, "strong"), (I, "em"), (U, "u"), (S, "s"), (MARK, "mark")] {
            if self.has(f) {
                t = format!("<{tag}>{t}</{tag}>")
            }
        }
        let mut attr = String::new();
        if self.size != 17 {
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
        if attr.is_empty() {
            t
        } else {
            format!(r#"<span style="{attr}">{t}</span>"#)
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
}
impl Page {
    fn push(&mut self, s: &str, style: Style) {
        self.text.push_str(s);
        self.styles
            .extend(std::iter::repeat_n(style, s.chars().count()));
    }
    fn parse(html: &str) -> Self {
        let token = Regex::new(r#"(?s)<(?:[^<>"']|"[^"]*"|'[^']*')*>|[^<]+|<"#).unwrap();
        let attrs = Regex::new(r#"([a-z-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap();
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
            let raw = t[1..t.len() - 1]
                .trim()
                .trim_end_matches('/')
                .to_ascii_lowercase();
            let tag = raw
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or("");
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
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    style.size = [32, 26, 22, 20, 18, 17][(tag.as_bytes()[1] - b'1') as usize];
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
            for a in attrs.captures_iter(&raw) {
                let v = (2..=4).find_map(|i| a.get(i)).unwrap().as_str();
                if &a[1] == "style" {
                    for pair in v.split(';') {
                        if let Some((key, val)) = pair.split_once(':') {
                            style.css(key.trim(), val.trim())
                        }
                    }
                } else {
                    style.css(&a[1], v)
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
    fn export(&self) -> String {
        let mut html = String::from("<p>");
        let mut buf = String::new();
        let mut old = Style::default();
        for (ch, &style) in self.text.chars().zip(&self.styles) {
            if (ch == '\n' || style != old) && !buf.is_empty() {
                html.push_str(&old.wrap(&buf));
                buf.clear()
            }
            old = style;
            if ch == '\n' {
                if html.ends_with("<p>") {
                    html.push_str("<br>")
                }
                html.push_str("</p><p>")
            } else {
                buf.push(ch)
            }
        }
        if !buf.is_empty() {
            html.push_str(&old.wrap(&buf))
        }
        if html.ends_with("<p>") {
            html.push_str("<br>")
        }
        html.push_str("</p>");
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
        self.marks
            .borrow_mut()
            .splice(i..i, std::iter::repeat_n(self.typing, n));
        n
    }
    fn delete_char_range(&mut self, r: Range<usize>) {
        self.begin();
        let len = self.marks.borrow().len();
        let range = r.start.min(len)..r.end.min(len);
        self.value.delete_char_range(range.clone());
        self.marks.borrow_mut().drain(range);
    }
}

fn layout(text: &str, styles: &[Style], width: f32, bold: bool) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    let mut start = 0;
    let mut prev = styles.first().copied().unwrap_or_default();
    let mut append = |s: &str, p: Style| {
        let size = p.size as f32;
        let family = if bold && p.has(B) {
            egui::FontFamily::Name("Bold".into())
        } else {
            egui::FontFamily::Proportional
        };
        let display = if p.has(MARK) {
            INK
        } else {
            look::text(p.color)
        };
        let line = egui::Stroke::new(1., display);
        job.append(
            s,
            0.,
            egui::TextFormat {
                font_id: egui::FontId::new(size, family),
                color: display,
                line_height: Some(size * 1.45),
                italics: p.has(I),
                underline: if p.has(U) { line } else { egui::Stroke::NONE },
                strikethrough: if p.has(S) { line } else { egui::Stroke::NONE },
                background: if p.has(MARK) {
                    Color32::from_rgb(255, 239, 153)
                } else {
                    Color32::TRANSPARENT
                },
                ..Default::default()
            },
        );
    };
    for ((idx, _), &style) in text.char_indices().zip(styles) {
        if style != prev {
            append(&text[start..idx], prev);
            start = idx;
            prev = style
        }
    }
    append(&text[start..], prev);
    job
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Undo,
    Redo,
    Toggle(u8),
    Size(u8),
    List(bool),
    Color(Color32),
    Reset,
}
pub struct Editor {
    original: String,
    page: Page,
    undo: Vec<Page>,
    redo: Vec<Page>,
    id: egui::Id,
    warning: bool,
}
impl Editor {
    pub fn new(html: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let warning = Regex::new("(?i)<(img|table|svg|video|a |iframe)|text-align:")
            .unwrap()
            .is_match(html);
        Self {
            original: html.to_owned(),
            page: Page::parse(html),
            undo: vec![],
            redo: vec![],
            id: egui::Id::new(("editor", NEXT.fetch_add(1, Ordering::Relaxed))),
            warning,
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
        let old = if !p.sel.is_empty() || matches!(action, List(_)) {
            Some(p.clone())
        } else {
            None
        };
        if let List(numbered) = action {
            p.list(numbered)
        } else {
            let flag_on = match action {
                Toggle(f) => !p.typing.has(f),
                _ => false,
            };
            for style in std::iter::once(&mut p.typing).chain(&mut p.styles[p.sel.clone()]) {
                match action {
                    Toggle(f) => {
                        if flag_on {
                            style.flags |= f
                        } else {
                            style.flags &= !f
                        }
                    }
                    Size(n) => style.size = n,
                    Color(c) => style.color = c,
                    Reset => *style = Style::default(),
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
        if ui.memory(|m| m.has_focus(self.id)) {
            ui.input_mut(|input| {
                use egui::{Key, Modifiers as M};
                if input.consume_key(M::COMMAND | M::SHIFT, Key::Z) {
                    act = Some(Redo)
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
        let active = self.page.typing;
        egui::Frame::new()
            .fill(look::panel())
            .corner_radius(10)
            .inner_margin(7)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    ui.spacing_mut().interact_size.y = 29.;
                    for (action, label, enabled, tip) in [
                        (Undo, "Deshacer", !self.undo.is_empty(), "Deshacer · Ctrl+Z"),
                        (Redo, "Rehacer", !self.redo.is_empty(), "Rehacer · Ctrl+Y"),
                    ] {
                        if ui
                            .add_enabled(
                                enabled,
                                egui::Button::new(RichText::new(label).size(14.)).frame(false),
                            )
                            .on_hover_text(tip)
                            .clicked()
                        {
                            act = Some(action)
                        }
                    }
                    ui.separator();
                    egui::ComboBox::from_id_salt(self.id.with("size"))
                        .width(102.)
                        .selected_text(match active.size {
                            32 => "Título".into(),
                            26 => "Subtítulo".into(),
                            22 => "Encabezado".into(),
                            17 => "Normal".into(),
                            n => format!("{n} px"),
                        })
                        .show_ui(ui, |ui| {
                            for (size, name) in [
                                (32, "Título"),
                                (26, "Subtítulo"),
                                (22, "Encabezado"),
                                (17, "Normal"),
                                (14, "Pequeño"),
                                (12, "Nota"),
                            ] {
                                if ui.selectable_label(active.size == size, name).clicked() {
                                    act = Some(Size(size))
                                }
                            }
                        });
                    for (f, label, tip) in [
                        (B, RichText::new("N").strong(), "Negrita · Ctrl+B"),
                        (I, RichText::new("K").italics(), "Cursiva · Ctrl+I"),
                        (U, RichText::new("S").underline(), "Subrayado · Ctrl+U"),
                        (S, RichText::new("T").strikethrough(), "Tachado"),
                        (
                            MARK,
                            RichText::new("ab")
                                .background_color(Color32::from_rgb(255, 239, 153))
                                .color(INK),
                            "Resaltar",
                        ),
                    ] {
                        if ui
                            .selectable_label(active.has(f), label.size(16.))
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
                            for (name, c) in [
                                ("Tinta", INK),
                                ("Azul", BLUE),
                                ("Verde", Color32::from_rgb(10, 120, 87)),
                                ("Rojo", Color32::from_rgb(191, 49, 65)),
                                ("Violeta", Color32::from_rgb(133, 61, 190)),
                            ] {
                                if ui
                                    .selectable_label(
                                        c == active.color,
                                        RichText::new(name).color(look::text(c)),
                                    )
                                    .clicked()
                                {
                                    act = Some(Color(c));
                                    ui.close_menu()
                                }
                            }
                        },
                    )
                    .response
                    .on_hover_text("Color del texto");
                    ui.separator();
                    for (action, label, tip) in [
                        (List(false), "•  Lista", "Viñetas"),
                        (List(true), "1.  Lista", "Numeración"),
                        (Reset, "Tx", "Quitar formato"),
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
    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        if let Some(action) = self.toolbar(ui) {
            changed = self.apply(action);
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
        ui.add_space(10.);
        let has_bold = ui.fonts(|f| {
            f.families()
                .contains(&egui::FontFamily::Name("Bold".into()))
        });
        egui::ScrollArea::vertical()
            .id_salt(self.id.with("scroll"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let width = (ui.available_width() - 12.).clamp(110., 820.);
                let margin = (width * 0.095).clamp(10., 74.) as i8;
                ui.vertical_centered(|ui| {
                    egui::Frame::new()
                        .fill(look::panel())
                        .stroke(egui::Stroke::new(1., look::line()))
                        .corner_radius(4)
                        .inner_margin(margin)
                        .show(ui, |ui| {
                            ui.set_width(width - 2. * margin as f32);
                            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                                let p = &mut self.page;
                                let marks = RefCell::new(std::mem::take(&mut p.styles));
                                let mut buf = Buffer {
                                    value: &mut p.text,
                                    marks: &marks,
                                    typing: p.typing,
                                    before: None,
                                };
                                let mut layouter = |ui: &egui::Ui, s: &str, w: f32| {
                                    ui.fonts(|f| {
                                        f.layout_job(layout(s, &marks.borrow(), w, has_bold))
                                    })
                                };
                                let output = TextEdit::multiline(&mut buf)
                                    .id(self.id)
                                    .cursor_at_end(false)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(42)
                                    .font(egui::FontId::proportional(17.))
                                    .frame(false)
                                    .margin(0)
                                    .layouter(&mut layouter)
                                    .show(ui);
                                let old = buf.before.map(|(text, styles)| Page {
                                    text,
                                    styles,
                                    sel: p.sel.clone(),
                                    typing: p.typing,
                                    modified: p.modified,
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
                            });
                        });
                });
                ui.add_space(20.);
            });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                        changed |= e.show(ui);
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
