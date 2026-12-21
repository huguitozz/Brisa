use crate::{editor::Editor as Text, look};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use eframe::egui::{self, RichText, TextEdit, TextureHandle, Ui, vec2};
use regex::Regex;
use std::{io::Cursor, path::Path, sync::Arc};
pub const MARKER: &str = "<!--brisa-document-1-->";
const SEP: &str = "<!--brisa-block-->";
#[derive(Clone)]
enum Block {
    Text(Text),
    Table(Vec<Vec<String>>),
    Task(bool, String),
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
}
impl Editor {
    pub fn new(html: &str) -> Self {
        let mut blocks = vec![];
        let special = Regex::new(r#"(?s)<table>.*?</table>|<img\b[^>]*\bwidth="[0-9]+"[^>]*\bsrc="data:image/(?:jpeg|png);base64,[A-Za-z0-9+/=]+"[^>]*/>|<p data-task="[01]">[☑☐] [^<]*</p>"#).unwrap();
        let attrs = Regex::new(r#"([a-z-]+)="([^"]*)""#).unwrap();
        let cell = Regex::new(r"(?s)<td>([^<]*)</td>").unwrap();
        let mut text_count = 0;
        let mut images = 0;
        let mut cells = 0;
        let html = html
            .split_once("<body><!--brisa-document-1-->")
            .map(|(_, tail)| tail.split_once("</body>").map_or(tail, |(body, _)| body))
            .unwrap_or(html);
        for fragment in html.trim_start_matches(MARKER).split(SEP) {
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
        if self.blocks.len() == 1 {
            return self.blocks[0].html(safe);
        }
        let mut out = String::from(MARKER);
        for (i, b) in self.blocks.iter().enumerate() {
            if i > 0 {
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
                    ui.separator();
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
                        "{} palabras  ·  {} caracteres",
                        self.words, self.chars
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
        ui.add_space(6.);
        let mut action = None;
        let count = self.blocks.len();
        let margin = self.margin;
        egui::ScrollArea::vertical().id_salt("doc-canvas").auto_shrink([false,false]).show(ui,|ui|{
 let width=(ui.available_width()-12.).clamp(180.,850.);
 ui.vertical_centered(|ui|{
 egui::Frame::new().fill(look::panel()).stroke(egui::Stroke::new(1.,look::line())).corner_radius(5).inner_margin(margin).show(ui,|ui|{
 ui.set_width((width-2.*margin as f32).max(100.));
 ui.set_min_height(960.);
 ui.with_layout(egui::Layout::top_down(egui::Align::Min),|ui|{
 for (i,block) in self.blocks.iter_mut().enumerate(){
 ui.push_id(i,|ui|{
 let mut active=false;
 let tools=|ui:&mut Ui,action:&mut Option<(usize,i32)>|{
 for (op,label,tip,enabled) in [(-1,"↑","Mover arriba",i>0),(1,"↓","Mover abajo",i+1<count),(0,"×","Quitar bloque",true)]{
 if ui.add_enabled(enabled,egui::Button::new(label).small()).on_hover_text(tip).clicked(){*action=Some((i,op))}
 }
 };
 match block {
 Block::Text(t)=>{
 changed|=t.body(ui,if i+1==count{if i==0{38}else{6}}else{1});active=t.focused(ui);
 }
 Block::Task(done,line)=>{
 let selected=self.active==i;
 ui.horizontal(|ui|{
 let c=ui.checkbox(done,"");changed|=c.changed();active|=c.clicked();
 let room=ui.available_width()-if selected{110.}else{4.};
 let edit=ui.add(TextEdit::singleline(line).desired_width(room.max(40.)).hint_text("Escribe una tarea").text_color(if *done{look::muted()}else{look::ink()}));
 if self.focus==Some(i){edit.request_focus();edit.scroll_to_me(None);self.focus=None}
 active|=edit.has_focus()||edit.clicked();changed|=edit.changed();
 if selected {
     tools(ui,&mut action);
 }
 if edit.lost_focus()&&ui.input(|s|s.key_pressed(egui::Key::Enter)){action=Some((i,2))}
 });}
 Block::Table(rows)=>{
 let selected=self.active==i;
 if selected {
 ui.horizontal_wrapped(|ui|{
 ui.small(format!("Tabla   {} × {}",rows.len(),rows[0].len()));
 if ui.small_button("+ Fila").clicked(){rows.push(vec![String::new();rows[0].len()]);changed=true}
 if rows[0].len()<12 && ui.small_button("+ Columna").clicked(){for row in rows.iter_mut(){row.push(String::new())}changed=true}
 if rows.len()>1 && rows.last().unwrap().iter().all(String::is_empty)&&ui.small_button("− Fila").clicked(){rows.pop();changed=true}
 if rows[0].len()>1 && rows.iter().all(|r|r.last().unwrap().is_empty())&&ui.small_button("− Columna").clicked(){for r in rows.iter_mut(){r.pop();}changed=true}
 tools(ui,&mut action);
 });
 }
 let w=((ui.available_width()-2.)/rows[0].len() as f32-10.).max(44.);
 egui::ScrollArea::horizontal().id_salt("cells").show(ui,|ui|{
 ui.spacing_mut().item_spacing=egui::Vec2::ZERO;
 for (r,row) in rows.iter_mut().enumerate(){
 ui.horizontal(|ui|{for cell in row{
 egui::Frame::new().fill(if r==0{look::soft()}else{look::panel()}).inner_margin(4).stroke(egui::Stroke::new(1.,look::line())).show(ui,|ui|{
 let edit=ui.add(TextEdit::singleline(cell).frame(false).desired_width(w));
 changed|=edit.changed();active|=edit.has_focus();
 });
 }});
 }
 });
 }
 Block::Picture{data,width,x,y,texture,failed}=>{
 let selected=self.active==i;
 if selected {
 ui.horizontal_wrapped(|ui|{
 ui.small("Imagen · arrástrala para moverla");
 ui.small("Ancho");changed|=ui.add(egui::Slider::new(width,60..=700).suffix(" px")).changed();
 if (*x != 0. || *y != 0.) && ui.small_button("Restablecer posición").clicked() {
     *x=0.; *y=0.; changed=true;
 }
 tools(ui,&mut action);
 });
 }
 if texture.is_none()&& !*failed{
 let img=B64.decode(data.split_once(',').unwrap().1).ok().and_then(|b|raster(&b).ok());
 if let Some(img)=img{
 let rgba=if img.width()>1000||img.height()>1000{img.thumbnail(1000,1000)}else{img}.to_rgba8();
 *texture=Some(ui.ctx().load_texture("foto",egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize,rgba.height() as usize],rgba.as_raw()),Default::default()));
 }else{*failed=true}
 }
 if let Some(tex)=texture{
 let size=tex.size_vec2();
 let avail=ui.available_width();
 let factor=(*width as f32).min(avail)/size.x.max(1.);
 let display=size*factor;
 let xmax=(avail-display.x).max(0.);
 let ymin=-(display.y-24.).max(0.);
 let ymax=1200.;
 *x=x.clamp(0.,xmax);
 *y=y.clamp(ymin,ymax);
 let (slot,_) = ui.allocate_exact_size(vec2(avail,display.y+8.+(*y).max(0.)),egui::Sense::hover());
 let rect=egui::Rect::from_min_size(slot.min+vec2(*x,*y),display);
 let resp=ui.interact(rect,ui.id().with("imagen"),egui::Sense::click_and_drag());
 if resp.dragged(){
     let d=resp.drag_delta();
     *x=(*x+d.x).clamp(0.,xmax);
     *y=(*y+d.y).clamp(ymin,ymax);
     changed=true;
 }
 if resp.hovered(){ui.ctx().set_cursor_icon(if resp.dragged(){egui::CursorIcon::Grabbing}else{egui::CursorIcon::Grab});}
 active|=resp.clicked()||resp.dragged();
 let p=ui.painter();
 p.rect_filled(rect.expand(2.),3.,look::panel());
 p.image(tex.id(),rect,egui::Rect::from_min_max(egui::pos2(0.,0.),egui::pos2(1.,1.)),egui::Color32::WHITE);
 if resp.hovered()||resp.dragged(){
     p.rect_stroke(rect.expand(2.),3.,egui::Stroke::new(1.5_f32,look::accent()),egui::StrokeKind::Inside);
 }
 let _=resp.on_hover_text("Arrastra para mover la imagen libremente por la página");
 }else{ui.small("No se pudo mostrar esta imagen.");}
 }
 }
 if active{self.active=i}
 });
 }
 });
 });});
 });
        if let Some((i, op)) = action {
            match op {
                0 => {
                    self.removed = Some((i, self.blocks.remove(i)));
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
    fn external_images_not_embedded() {
        let doc = Editor::new("<img src=\"https://example.org/a.jpg\"><p>ejemplo</p>");
        assert!(!doc.safe_html().contains("https://"));
        assert!(Block::image(b"garbage").is_err());
    }
}
