use crate::look;
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use eframe::egui::{self, Button, Color32 as Color, RichText as Text, ScrollArea, TextEdit, Ui};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path, sync::Arc};

const BLUE: Color = Color::from_rgb(36, 92, 229);
const FOLDERS: [(&str, &str); 6] = [
    ("inbox", "Recibidos"),
    ("star", "Destacados"),
    ("sent", "Enviados"),
    ("draft", "Borradores"),
    ("archive", "Archivados"),
    ("trash", "Papelera"),
];
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn id(v: &Value) -> i64 {
    v["id"].as_i64().unwrap_or_default()
}
fn subject(m: &Value) -> &str {
    let t = s(&m["subject"]);
    if t.is_empty() { "(Sin asunto)" } else { t }
}
fn stamp(v: &Value, full: bool) -> String {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(s(v)) else {
        return String::new();
    };
    let t = t.with_timezone(&chrono::Local);
    t.format(if full {
        "%d/%m/%Y · %H:%M"
    } else if t.date_naive() == chrono::Local::now().date_naive() {
        "%H:%M"
    } else {
        "%d/%m/%y"
    })
    .to_string()
}
fn action(ui: &mut Ui, title: &str, width: f32) -> bool {
    ui.add_sized(
        [width, 36.],
        Button::new(Text::new(title).color(Color::WHITE).strong().size(15.))
            .fill(BLUE)
            .corner_radius(9),
    )
    .clicked()
}
fn tag_color(label: &str) -> Color {
    match label {
        "Estudios" => Color::from_rgb(0, 122, 92),
        "Personal" => Color::from_rgb(134, 58, 187),
        "Proyectos" => BLUE,
        _ => Color::from_rgb(176, 82, 16),
    }
}
fn file(path: &Path, max: u64) -> Result<Value> {
    ensure!(
        fs::metadata(path)?.len() <= max,
        "El archivo supera el límite de {} MiB",
        max >> 20
    );
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let data = fs::read(path)?;
    Ok(json!({"name":name,"size":data.len(),"data":STANDARD.encode(data)}))
}
#[derive(Default)]
struct Draft {
    current: Option<i64>,
    to: String,
    subject: String,
    body: String,
    files: Vec<Value>,
}
impl Draft {
    fn edit(m: &Value) -> Self {
        Self {
            current: Some(id(m)),
            to: s(&m["to"]).into(),
            subject: s(&m["subject"]).into(),
            body: s(&m["body"]).into(),
            files: arr(&m["attachments"]).to_vec(),
        }
    }
    fn reply(m: &Value, me: &str, forward: bool) -> Self {
        let sender = s(&m["sender"]);
        let email = sender
            .split_once('<')
            .and_then(|(_, v)| v.split_once('>'))
            .map(|(v, _)| v)
            .unwrap_or(sender);
        let to = if forward {
            ""
        } else if sender == me {
            s(&m["to"])
        } else {
            email
        };
        Self {
            current: None,
            to: to.into(),
            subject: format!("{}: {}", if forward { "Fwd" } else { "Re" }, subject(m)),
            body: format!(
                "\n\nEl {}, {} escribió:\n> {}",
                stamp(&m["date"], true),
                sender,
                s(&m["body"]).replace('\n', "\n> ")
            ),
            files: if forward {
                arr(&m["attachments"]).to_vec()
            } else {
                vec![]
            },
        }
    }
    fn render(&mut self, ui: &mut Ui, data: &Value, notice: &mut String) -> Command {
        let mut cmd = Command::None;
        ui.horizontal_wrapped(|ui| {
            ui.heading(if self.current.is_some() {
                "Editar borrador"
            } else {
                "Nuevo mensaje"
            });
            ui.label(
                Text::new(format!(
                    "De {}  ·  {}",
                    s(&data["me"]),
                    if data["smtp"] == true {
                        "SMTP activo"
                    } else {
                        "Solo correo @local"
                    }
                ))
                .color(look::muted()),
            );
        });
        ui.add_space(12.);
        ui.horizontal(|ui| {
            ui.label("Para");
            ui.add(
                TextEdit::singleline(&mut self.to)
                    .hint_text("Direcciones separadas por comas")
                    .desired_width((ui.available_width() - 105.).max(60.)),
            );
            ui.menu_button("Buzones", |ui| {
                for a in arr(&data["accounts"]) {
                    if ui.button(s(a)).clicked() {
                        if !self.to.is_empty() {
                            self.to.push_str(", ")
                        }
                        self.to.push_str(s(a));
                        ui.close_menu();
                    }
                }
            });
        });
        ui.add(
            TextEdit::singleline(&mut self.subject)
                .hint_text("Asunto")
                .desired_width(f32::INFINITY),
        );
        let height = (ui.available_height() - 138.).max(85.);
        ScrollArea::vertical()
            .id_salt("texto_mensaje")
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_sized(
                    [ui.available_width(), height],
                    TextEdit::multiline(&mut self.body)
                        .hint_text("Escribe tu mensaje…")
                        .font(egui::TextStyle::Body)
                        .desired_width(f32::INFINITY),
                );
            });
        ui.add_space(8.);
        let mut remove = None;
        ScrollArea::vertical()
            .id_salt("adjuntos")
            .max_height(52.)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (i, f) in self.files.iter().enumerate() {
                        if ui
                            .button(format!("{}  ×", s(&f["name"])))
                            .on_hover_text("Quitar archivo")
                            .clicked()
                        {
                            remove = Some(i)
                        }
                    }
                });
            });
        if let Some(idx) = remove {
            self.files.remove(idx);
        }
        ui.horizontal_wrapped(|ui| {
            if action(ui, "Enviar", 100.) {
                cmd = Command::Submit(false)
            }
            if ui.button("Adjuntar").clicked() {
                if let Some(paths) = rfd::FileDialog::new().pick_files() {
                    let mut size = self
                        .files
                        .iter()
                        .map(|f| f["size"].as_u64().unwrap_or(0))
                        .sum::<u64>();
                    for path in paths {
                        match file(&path, 25 << 20) {
                            Ok(f) => {
                                size += f["size"].as_u64().unwrap_or(0);
                                if size > 25 << 20 {
                                    *notice = "El total supera 25 MiB.".into();
                                    break;
                                }
                                self.files.push(f)
                            }
                            Err(e) => {
                                *notice = e.to_string();
                                break;
                            }
                        }
                    }
                }
            }
            if ui.button("Guardar borrador").clicked() {
                cmd = Command::Submit(true)
            }
            ui.menu_button("Descartar", |ui| {
                if ui.button("Confirmar descarte").clicked() {
                    cmd = Command::Discard;
                    ui.close_menu()
                }
            });
        });
        cmd
    }
}
#[derive(Default)]
enum Command {
    #[default]
    None,
    Reload,
    Import,
    Sync,
    Account(String),
    Update(Value),
    Open(i64),
    Download(i64),
    Submit(bool),
    Discard,
}
#[derive(Default)]
pub struct Inbox {
    pub sync_status: std::collections::BTreeMap<String, String>,
    pub force_sync: Option<String>,
    data: Option<Arc<Value>>,
    folder: usize,
    label: String,
    opened: Option<i64>,
    checked: BTreeSet<i64>,
    draft: Option<Draft>,
    query: String,
    unread: bool,
    pub setup_request: Option<String>,
    new_label: String,
    mime: Option<Option<String>>,
    plain: bool,
    recovery: Option<(i64, std::sync::mpsc::Receiver<Option<bool>>)>,
}
impl Inbox {
    pub fn invalidate(&mut self) {
        self.data = None;
    }
    fn reset(&mut self) {
        self.opened = None;
        self.mime = None;
        self.checked.clear();
    }
    fn run(&mut self, db: &Connection, cmd: Command, notice: &mut String) -> Result<()> {
        let post = |path: &str, obj: Value| crate::api(db, path, Some(obj));
        match cmd {
            Command::None => return Ok(()),
            Command::Reload => {}
            Command::Account(me) => {
                post("/api/account", json!({"me":me}))?;

                self.folder = 0;
                self.label.clear();
                self.unread = false;
                self.reset();
            }
            Command::Update(mut fields) => {
                if !fields["ids"].is_array() {
                    fields["ids"] = if let Some(i) = self.opened {
                        json!([i])
                    } else {
                        json!(self.checked)
                    };
                }
                post("/api/update", fields.clone())?;
                if !fields["starred"].is_boolean() {
                    self.reset();
                    self.new_label.clear();
                }
            }
            Command::Open(i) => {
                post("/api/update", json!({"ids":[i],"unread":false}))?;
                let me = self.data.as_ref().map(|d| s(&d["me"])).unwrap_or_default();
                self.mime = crate::mail::read_mime(db, me, i)?;
                self.plain = false;
                self.opened = Some(i);
                self.checked.clear();
            }
            Command::Submit(save) => {
                let Some(d) = &self.draft else { return Ok(()) };
                post(
                    if save { "/api/draft" } else { "/api/send" },
                    json!({"id":d.current,"to":d.to,"subject":d.subject,"body":d.body,"attachments":d.files}),
                )?;
                *notice = if save {
                    "Borrador guardado"
                } else {
                    "Mensaje enviado"
                }
                .into();
                self.draft = None;
                self.reset();
            }
            Command::Discard => {
                if let Some(i) = self.draft.as_ref().and_then(|d| d.current) {
                    post("/api/update", json!({"ids":[i],"folder":"trash"}))?;
                }
                self.draft = None;
                self.reset();
            }
            Command::Download(i) => {
                let f = crate::api(db, &format!("/api/attachment/{i}"), None)?;
                let name = s(&f["name"])
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or("adjunto")
                    .replace(':', "_");
                if let Some(path) = rfd::FileDialog::new().set_file_name(name).save_file() {
                    fs::write(path, STANDARD.decode(s(&f["data"]))?)?;
                    *notice = "Adjunto guardado".into();
                }
                return Ok(());
            }
            Command::Import => {
                let Some(path) = rfd::FileDialog::new()
                    .add_filter("Correo", &["eml", "mbox"])
                    .add_filter("Todos", &["*"])
                    .pick_file()
                else {
                    return Ok(());
                };
                let r = post("/api/import", file(&path, 64 << 20)?)?;
                *notice = format!("Mensajes importados: {}", r["count"]);
                self.folder = 0;
                self.label.clear();
                self.unread = false;
                self.reset();
            }
            Command::Sync => {
                if let Some(data) = &self.data {
                    self.force_sync = Some(s(&data["me"]).into());
                }
                return Ok(());
            }
        }
        self.data = None;
        Ok(())
    }
    fn sidebar(&mut self, ui: &mut Ui, data: &Value, labels: &BTreeSet<&str>, cmd: &mut Command) {
        let msgs = arr(&data["messages"]);
        if action(ui, "+  Redactar", ui.available_width()) {
            self.draft = Some(Draft::default());
        }
        ui.add_space(12.);
        for (i, (key, name)) in FOLDERS.iter().enumerate() {
            let count = msgs
                .iter()
                .filter(|m| belongs(m, i, "") && (*key == "draft" || m["unread"] == true))
                .count();
            let active = self.folder == i && self.label.is_empty();
            if side_entry(ui, name, active, look::ink(), Some((i, count))) {
                self.folder = i;
                self.label.clear();
                self.unread = false;
                self.reset();
            }
        }
        ui.add_space(14.);
        if !labels.is_empty() {
            ui.separator();
            ui.label(
                Text::new("ETIQUETAS")
                    .size(11.)
                    .strong()
                    .color(look::muted()),
            );
        }
        for &label in labels {
            if side_entry(ui, label, self.label == label, tag_color(label), None) {
                self.label = label.into();
                self.unread = false;
                self.reset();
            }
        }
        ui.add_space(12.);
        ui.separator();
        if ui.button("Importar EML o MBOX").clicked() {
            *cmd = Command::Import
        }
        ui.add_space(10.);
        ui.label(Text::new("CUENTA").size(11.).strong().color(look::muted()));
        egui::ComboBox::from_id_salt("perfil_correo")
            .width(ui.available_width())
            .selected_text(s(&data["me"]))
            .show_ui(ui, |ui| {
                for account in arr(&data["accounts"]) {
                    if ui
                        .selectable_label(account == &data["me"], s(account))
                        .clicked()
                    {
                        *cmd = Command::Account(s(account).into());
                    }
                }
            });
        if data["imap"] == true {
            let info = self
                .sync_status
                .get(s(&data["me"]))
                .map(|s| s.as_str())
                .unwrap_or("Preparando IMAP…");
            ui.horizontal_wrapped(|ui| {
                if info.starts_with("Sincronizando") {
                    ui.add(egui::Spinner::new().size(13.));
                }
                ui.label(
                    Text::new(info)
                        .size(13.)
                        .color(if info.starts_with("Error") {
                            look::text(Color::from_rgb(195, 64, 48))
                        } else {
                            look::muted()
                        }),
                )
                .on_hover_text("Revisión automática cada 2 minutos");
            });
        }
        if ui.button("+ Añadir correo").clicked() {
            self.setup_request = Some(String::new());
        }
        let email = s(&data["me"]);
        if !email.ends_with("@local")
            && data["imap"] != true
            && ui.button("Conectar cuenta").clicked()
        {
            self.setup_request = Some(email.to_owned());
        }
    }
    fn toolbar(
        &mut self,
        ui: &mut Ui,
        labels: &BTreeSet<&str>,
        mark_read: bool,
        cmd: &mut Command,
    ) {
        if ui.button("Archivar").clicked() {
            *cmd = Command::Update(json!({"folder":"archive"}))
        }
        if ui.button("A Recibidos").clicked() {
            *cmd = Command::Update(json!({"folder":"inbox"}))
        }
        if ui
            .button(if mark_read {
                "Marcar leído"
            } else {
                "Marcar sin leer"
            })
            .clicked()
        {
            *cmd = Command::Update(json!({"unread":!mark_read}))
        }
        ui.menu_button("Etiqueta", |ui| {
            for label in labels {
                if ui.button(*label).clicked() {
                    *cmd = Command::Update(json!({"label":label}));
                    ui.close_menu()
                }
            }
            if ui.button("Quitar etiqueta").clicked() {
                *cmd = Command::Update(json!({"label":""}));
                ui.close_menu()
            }
            ui.separator();
            ui.add(
                TextEdit::singleline(&mut self.new_label)
                    .hint_text("Nueva etiqueta")
                    .char_limit(100)
                    .desired_width(150.),
            );
            if ui
                .add_enabled(
                    !self.new_label.trim().is_empty(),
                    Button::new("Crear y asignar"),
                )
                .clicked()
            {
                *cmd = Command::Update(json!({"label":self.new_label.trim()}));
                ui.close_menu();
            }
        });
        if ui.button("Papelera").clicked() {
            *cmd = Command::Update(json!({"folder":"trash"}))
        }
    }
    fn read(
        &mut self,
        db: &Connection,
        ui: &mut Ui,
        m: &Value,
        me: &str,
        labels: &BTreeSet<&str>,
        cmd: &mut Command,
    ) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Volver").clicked() {
                self.reset()
            }
            if ui
                .button(if m["starred"] == true {
                    "Quitar destacado"
                } else {
                    "Destacar"
                })
                .clicked()
            {
                *cmd = Command::Update(json!({"ids":[id(m)],"starred":m["starred"]!=true}))
            }
            self.toolbar(ui, labels, m["unread"] == true, cmd);
        });
        ui.separator();
        ScrollArea::vertical()
            .id_salt(("leer", id(m)))
            .show(ui, |ui| {
                ui.add_space(12.);
                ui.heading(subject(m));
                ui.add_space(8.);
                ui.strong(s(&m["sender"]));
                ui.label(
                    Text::new(format!(
                        "Para {}   ·   {}",
                        s(&m["to"]),
                        stamp(&m["date"], true)
                    ))
                    .color(look::muted()),
                );
                ui.add_space(10.);
                if let Some(Some(html))=&self.mime {
                    ui.horizontal(|ui|{
                        ui.selectable_value(&mut self.plain,false,"Con formato");
                        ui.selectable_value(&mut self.plain,true,"Texto plano");
                    });
                    ui.add_space(10.);
                    if !self.plain {crate::mailview::show(ui,html);}
                } else if self.mime.is_none() && crate::imap::enabled(me) && !matches!(s(&m["folder"]),"sent"|"draft") && m["label"]!="Importado" {
                    if self.recovery.is_some() {
                        ui.label("Buscando el original en el servidor…");
                    } else if ui.button("Recuperar formato original").on_hover_text("Busca en INBOX el HTML de este mensaje antiguo. Se conserva el texto local.").clicked(){
                        if let Some(path)=db.path(){
                            let path=path.to_owned();
                            let me=me.to_owned();
                            let mid=id(m);
                            let ctx=ui.ctx().clone();
                            let (tx,rx)=std::sync::mpsc::channel();
                            self.recovery=Some((mid,rx));
                            std::thread::spawn(move||{
                                let _=tx.send(crate::imap::recover(&path,&me,mid).ok());
                                ctx.request_repaint();
                            });
                        }
                    }
                }
                if self.plain || self.mime.as_ref().and_then(Option::as_ref).is_none(){
                    ui.add(egui::Label::new(Text::new(s(&m["body"])).size(16.)).wrap().selectable(true));
                }
                ui.add_space(15.);
                for f in arr(&m["attachments"]) {
                    if ui
                        .button(format!(
                            "Guardar {} ({} KB)",
                            s(&f["name"]),
                            f["size"].as_u64().unwrap_or(0).div_ceil(1024)
                        ))
                        .clicked()
                    {
                        *cmd = Command::Download(id(f))
                    }
                }
                ui.add_space(15.);
                ui.horizontal(|ui| {
                    if action(ui, "Responder", 116.) {
                        self.draft = Some(Draft::reply(m, me, false))
                    }
                    if ui.button("Reenviar").clicked() {
                        self.draft = Some(Draft::reply(m, me, true))
                    }
                });
            });
    }
    fn list(&mut self, ui: &mut Ui, data: &Value, labels: &BTreeSet<&str>, cmd: &mut Command) {
        let title = if self.label.is_empty() {
            FOLDERS[self.folder].1
        } else {
            &self.label
        };
        ui.horizontal_wrapped(|ui| {
            ui.heading(title);
            ui.add_space(12.);
            if ui.selectable_label(!self.unread, "Todos").clicked() {
                self.unread = false;
                self.checked.clear();
            }
            if ui.selectable_label(self.unread, "Sin leer").clicked() {
                self.unread = true;
                self.checked.clear();
            }
            if ui.button("Actualizar").clicked() {
                *cmd = if data["imap"] == true {
                    Command::Sync
                } else {
                    Command::Reload
                }
            }
        });
        let terms = self.query.split_whitespace().collect::<Vec<_>>();
        let rows: Vec<_> = arr(&data["messages"])
            .iter()
            .filter(|m| {
                if !belongs(m, self.folder, &self.label) || (self.unread && m["unread"] != true) {
                    return false;
                }
                if terms.is_empty() {
                    return true;
                }
                let mut haystack = format!(
                    "{} {} {} {} {}",
                    s(&m["sender"]),
                    s(&m["to"]),
                    s(&m["subject"]),
                    s(&m["label"]),
                    s(&m["body"])
                );
                for f in arr(&m["attachments"]) {
                    haystack.push_str(s(&f["name"]));
                }
                let haystack = haystack.to_lowercase();
                terms.iter().all(|term| haystack.contains(*term))
            })
            .collect();
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            let mut all = !rows.is_empty() && self.checked.len() == rows.len();
            if ui
                .checkbox(&mut all, "")
                .on_hover_text("Seleccionar todos")
                .changed()
            {
                self.checked.clear();
                if all {
                    self.checked.extend(rows.iter().map(|m| id(m)));
                }
            }
            if self.checked.is_empty() {
                ui.label(
                    Text::new(format!(
                        "{} {}",
                        rows.len(),
                        if rows.len() == 1 {
                            "mensaje"
                        } else {
                            "mensajes"
                        }
                    ))
                    .color(look::muted()),
                );
            } else {
                ui.label(self.checked.len().to_string());
                let mark = rows
                    .iter()
                    .any(|m| self.checked.contains(&id(m)) && m["unread"] == true);
                self.toolbar(ui, labels, mark, cmd);
            }
        });
        ui.separator();
        if rows.is_empty() {
            ui.add_space(44.);
            ui.vertical_centered(|ui| {
                if self.folder == 0
                    && self.query.is_empty()
                    && self.label.is_empty()
                    && !self.unread
                {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(84., 84.), egui::Sense::hover());
                    let p = ui.painter();
                    p.circle_filled(r.center(), 40., look::soft());
                    let env = egui::Rect::from_center_size(r.center(), egui::vec2(42., 30.));
                    p.rect_filled(env, 5., BLUE);
                    p.line_segment(
                        [env.left_top() + egui::vec2(2., 3.), env.center()],
                        (2., Color::WHITE),
                    );
                    p.line_segment(
                        [env.right_top() + egui::vec2(-2., 3.), env.center()],
                        (2., Color::WHITE),
                    );
                    ui.heading("Tu bandeja está vacía");
                    ui.label(
                        Text::new(if data["imap"] == true {
                            "Brisa comprueba tu correo automáticamente cada 2 minutos."
                        } else {
                            "Aquí aparecerán los mensajes que recibas o importes."
                        })
                        .color(look::muted()),
                    );
                } else {
                    ui.label("No hay mensajes en esta vista.");
                }
            });
            return;
        }
        ScrollArea::vertical()
            .id_salt((
                "lista_correo",
                self.folder,
                &self.label,
                self.unread,
                &self.query,
            ))
            .show_rows(ui, 62., rows.len(), |ui, range| {
                for i in range {
                    let m = rows[i];
                    let key = id(m);
                    match row(ui, m, s(&data["me"]), self.checked.contains(&key)) {
                        Some(0) => {
                            if !self.checked.remove(&key) {
                                self.checked.insert(key);
                            }
                        }
                        Some(1) => {
                            *cmd =
                                Command::Update(json!({"ids":[key],"starred":m["starred"]!=true}))
                        }
                        Some(_) => {
                            if m["folder"] == "draft" {
                                self.draft = Some(Draft::edit(m))
                            } else {
                                *cmd = Command::Open(key)
                            }
                        }
                        None => {}
                    }
                }
            });
    }
    pub fn show(&mut self, ui: &mut Ui, db: &Connection, search: &str, notice: &mut String) {
        if self.data.is_none() {
            match crate::api(db, "/api/mail", None) {
                Ok(data) => self.data = Some(Arc::new(data)),
                Err(e) => {
                    ui.label(format!("No se pudo abrir el buzón: {e}"));
                    return;
                }
            }
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        if let Some((mid, rx)) = &self.recovery {
            let result = rx.try_recv();
            if !matches!(result, Err(std::sync::mpsc::TryRecvError::Empty)) {
                *notice=match result{
                    Ok(Some(true))=>"Formato original recuperado",
                    Ok(Some(false))=>"El original solo contiene texto plano",
                    _=>"No se pudo verificar un original único en INBOX. Se conserva el texto local."
                }.into();
                if self.opened == Some(*mid) {
                    self.mime =
                        crate::mail::read_mime(db, s(&data["me"]), *mid).unwrap_or_default();
                }
                self.recovery = None;
            }
        }
        let query = search.trim().to_lowercase();
        if self.query != query {
            self.query = query;
            self.reset()
        }
        let mut labels = BTreeSet::new();
        for m in arr(&data["messages"]) {
            let label = s(&m["label"]);
            if !label.is_empty() {
                labels.insert(label);
            }
        }
        let mut cmd = Command::None;
        ui.visuals_mut().override_text_color = Some(look::ink());
        ui.spacing_mut().button_padding = egui::vec2(9., 6.);
        egui::SidePanel::left("carpetas")
            .exact_width(195.)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(look::bg()).inner_margin(12))
            .show_inside(ui, |ui| {
                ui.add_enabled_ui(self.draft.is_none(), |ui| {
                    ScrollArea::vertical()
                        .id_salt("lateral_correo")
                        .show(ui, |ui| self.sidebar(ui, &data, &labels, &mut cmd));
                });
            });
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(look::panel())
                    .inner_margin(18)
                    .corner_radius(14),
            )
            .show_inside(ui, |ui| {
                crate::transition(
                    ui,
                    (self.folder, self.draft.is_some(), self.opened, &self.label),
                );
                if let Some(draft) = &mut self.draft {
                    cmd = draft.render(ui, &data, notice);
                } else if let Some(m) = arr(&data["messages"])
                    .iter()
                    .find(|m| Some(id(m)) == self.opened)
                {
                    self.read(db, ui, m, s(&data["me"]), &labels, &mut cmd);
                } else {
                    self.list(ui, &data, &labels, &mut cmd);
                }
            });
        if !matches!(cmd, Command::None) {
            if let Err(e) = self.run(db, cmd, notice) {
                *notice = e.to_string();
            }
            ui.ctx().request_repaint();
        }
    }
}
fn belongs(m: &Value, folder: usize, label: &str) -> bool {
    if !label.is_empty() {
        m["folder"] != "trash" && m["label"] == label
    } else if folder == 1 {
        m["folder"] != "trash" && m["starred"] == true
    } else {
        m["folder"] == FOLDERS[folder].0
    }
}
fn side_entry(
    ui: &mut Ui,
    title: &str,
    selected: bool,
    color: Color,
    folder: Option<(usize, usize)>,
) -> bool {
    let (r, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 33.), egui::Sense::click());
    let p = ui.painter_at(r);
    let amount = ui
        .ctx()
        .animate_bool_with_time(response.id, selected || response.hovered(), 0.15);
    if amount > 0. {
        p.rect_filled(
            r,
            8.,
            crate::mix(
                look::bg()..=if selected {
                    look::soft()
                } else {
                    look::hover()
                },
                amount,
            ),
        );
    }
    if let Some((kind, count)) = folder {
        look::folder(
            &p,
            r.left_center() + egui::vec2(18., 0.),
            kind,
            if selected {
                look::accent()
            } else {
                look::muted()
            },
        );
        if count > 0 {
            let center = r.right_center() - egui::vec2(19., 0.);
            p.rect_filled(
                egui::Rect::from_center_size(center, egui::vec2(32., 21.)),
                9,
                if selected { BLUE } else { look::panel() },
            );
            let label = if count > 99 {
                "99+".to_string()
            } else {
                count.to_string()
            };
            p.text(
                center,
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(12.),
                if selected {
                    Color::WHITE
                } else {
                    look::muted()
                },
            );
        }
    } else {
        p.circle_filled(r.left_center() + egui::vec2(17., 0.), 4., look::text(color));
    }
    p.text(
        r.left_center() + egui::vec2(36., 0.),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(14.),
        if selected {
            look::accent()
        } else {
            look::ink()
        },
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}
fn contact_label(raw: &str) -> String {
    let raw = raw.trim();
    if let Ok(addresses) = mailparse::addrparse(raw) {
        if let Some(mailparse::MailAddr::Single(first)) = addresses.first() {
            let name = first
                .display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| first.addr.strip_suffix("@local").unwrap_or(&first.addr));
            return if addresses.len() > 1 {
                format!("{name} +{}", addresses.len() - 1)
            } else {
                name.to_owned()
            };
        }
    }
    raw.strip_suffix("@local").unwrap_or(raw).to_owned()
}

#[test]
fn compact_contacts() {
    assert_eq!(
        contact_label(r#""María, Ana" <ana@example.org>"#),
        "María, Ana"
    );
    assert_eq!(contact_label("Google <alerts@example.org>"), "Google");
    assert_eq!(contact_label("<alerts@example.org>"), "alerts@example.org");
    assert_eq!(contact_label("ana@local"), "ana");
    assert_eq!(
        contact_label("Ana <ana@example.org>, bob@example.org"),
        "Ana +1"
    );
}

fn row(ui: &mut Ui, m: &Value, me: &str, checked: bool) -> Option<u8> {
    use egui::{Align2, FontId, Rect, pos2, vec2};
    let (r, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 62.), egui::Sense::click());
    let p = ui.painter_at(r);
    let unread = m["unread"] == true;
    let x = r.left();
    let y = r.center().y;
    let bg = if checked {
        look::soft()
    } else if response.hovered() {
        look::hover()
    } else if unread {
        look::choose(Color::from_rgb(243, 248, 255), Color::from_rgb(30, 44, 68))
    } else {
        look::panel()
    };
    p.rect_filled(r, 6., bg);
    p.line_segment([r.left_bottom(), r.right_bottom()], (1., look::line()));
    let check = Rect::from_center_size(pos2(x + 16., y), vec2(16., 16.));
    p.rect_filled(
        check,
        3.,
        if checked {
            BLUE
        } else {
            Color::from_rgb(173, 184, 204)
        },
    );
    if checked {
        p.line_segment(
            [pos2(x + 11., y), pos2(x + 15., y + 4.)],
            (2., Color::WHITE),
        );
        p.line_segment(
            [pos2(x + 15., y + 4.), pos2(x + 21., y - 4.)],
            (2., Color::WHITE),
        );
    } else {
        p.rect_filled(check.shrink(1.4), 2., bg);
    }
    let star = m["starred"] == true;
    let center = pos2(x + 45., y);
    let gold = Color::from_rgb(236, 161, 22);
    let points: Vec<_> = (0..10)
        .map(|i| {
            let angle = i as f32 * std::f32::consts::PI / 5.;
            center + vec2(angle.sin(), -angle.cos()) * if i % 2 == 0 { 10. } else { 5. }
        })
        .collect();
    for i in 0..10 {
        let a = points[i];
        let b = points[(i + 1) % 10];
        if star {
            p.add(egui::Shape::convex_polygon(
                vec![center, a, b],
                gold,
                egui::Stroke::NONE,
            ));
        }
        p.line_segment(
            [a, b],
            (
                1.4,
                if star {
                    gold
                } else {
                    Color::from_rgb(151, 166, 193)
                },
            ),
        );
    }
    let sender = s(&m["sender"]);
    let contact = if sender == me { s(&m["to"]) } else { sender };
    let label = contact_label(contact);
    let name = if sender == me {
        format!("Para: {label}")
    } else {
        label.clone()
    };
    let wide = r.width() > 640.;
    let right = r.right() - 9.;
    let start = x + if wide { 105. } else { 65. };
    if wide {
        let c = pos2(x + 81., y);
        let tint = [
            BLUE,
            Color::from_rgb(0, 130, 131),
            Color::from_rgb(135, 72, 194),
            Color::from_rgb(197, 81, 49),
        ][sender.bytes().map(usize::from).sum::<usize>() % 4];
        p.circle_filled(c, 16., crate::mix(look::panel()..=tint, 0.19));
        let initial = label
            .chars()
            .find(|c| c.is_alphanumeric())
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        p.text(
            c,
            Align2::CENTER_CENTER,
            initial,
            FontId::new(15., egui::FontFamily::Name("Bold".into())),
            look::text(tint),
        );
    }
    let split = if wide {
        start + (r.width() * 0.18).clamp(146., 255.)
    } else {
        start
    };
    let primary = if unread { look::ink() } else { look::muted() };
    let draw = |left: f32, end: f32, y: f32, text: &str, size: f32, color: Color| {
        if end > left {
            let font = if unread && size == 15. {
                FontId::new(size, egui::FontFamily::Name("Bold".into()))
            } else {
                FontId::proportional(size)
            };
            let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(end - left);
            let galley = p.layout_job(job);
            p.galley(pos2(left, y - galley.size().y / 2.), galley, color);
        }
    };
    draw(
        start,
        if wide { split - 10. } else { right - 82. },
        if wide { y } else { y - 11. },
        &name,
        15.,
        primary,
    );
    draw(
        split,
        if wide { right - 82. } else { right - 8. },
        if wide { y - 11. } else { y + 11. },
        subject(m),
        15.,
        primary,
    );
    if wide {
        let preview = s(&m["body"])
            .chars()
            .take(180)
            .collect::<String>()
            .replace(['\n', '\r'], " ");
        draw(split, right - 115., y + 11., &preview, 13., look::muted());
        let tag = s(&m["label"]);
        let suffix = if arr(&m["attachments"]).is_empty() {
            tag.into()
        } else if tag.is_empty() {
            "Adjunto".to_owned()
        } else {
            format!("{tag} +")
        };
        draw(
            right - 104.,
            right,
            y + 11.,
            &suffix,
            12.,
            look::text(tag_color(tag)),
        );
    }
    p.text(
        pos2(right, y - 11.),
        Align2::RIGHT_CENTER,
        stamp(&m["date"], false),
        FontId::proportional(13.),
        primary,
    );
    if unread {
        p.circle_filled(pos2(x + 3., y), 2.6, BLUE);
    }
    let res = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let offset = res.hover_pos().map_or(100., |pos| pos.x - x);
    let code = if offset < 31. {
        0
    } else if offset < 60. {
        1
    } else {
        2
    };
    let click = res.clicked();
    res.on_hover_text(match code {
        0 => "Seleccionar",
        1 => {
            if star {
                "Quitar destacado"
            } else {
                "Destacar"
            }
        }
        _ => contact,
    });
    click.then_some(code)
}
impl Inbox {
    pub fn flush(&mut self, db: &Connection) -> Result<()> {
        if let Some(d) = self.draft.as_mut() {
            if d.to.is_empty() && d.subject.is_empty() && d.body.is_empty() && d.files.is_empty() {
                return Ok(());
            }
            let saved = crate::api(
                db,
                "/api/draft",
                Some(
                    json!({"id":d.current,"to":d.to,"subject":d.subject,"body":d.body,"attachments":d.files}),
                ),
            )?;
            d.current = Some(id(&saved));
            self.data = None;
            let data = crate::api(db, "/api/mail", None)?;
            if let Some(msg) = arr(&data["messages"])
                .iter()
                .find(|m| Some(id(m)) == d.current)
            {
                d.files = arr(&msg["attachments"]).to_vec();
            }
            self.data = Some(Arc::new(data));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backup_then_send_preserves_attachment() -> Result<()> {
        let db = Connection::open_in_memory()?;
        crate::mail::init(&db)?;
        crate::api(&db, "/api/account", Some(json!({"me":"hugo"})))?;
        let mut inbox = Inbox {
            draft: Some(Draft {
                to: "alex@local".into(),
                subject: "Archivo de prueba".into(),
                files: vec![json!({"name":"prueba.txt","data":"SG9sYQ=="})],
                ..Default::default()
            }),
            ..Default::default()
        };
        inbox.flush(&db)?;
        inbox.flush(&db)?;
        let list = crate::api(&db, "/api/mail", None)?;
        assert_eq!(
            arr(&list["messages"])
                .iter()
                .filter(|m| m["folder"] == "draft")
                .count(),
            1
        );
        let mut notice = String::new();
        inbox.run(&db, Command::Submit(false), &mut notice)?;
        inbox.run(&db, Command::Account("alex".into()), &mut notice)?;
        let list = crate::api(&db, "/api/mail", None)?;
        let f = &list["messages"][0]["attachments"][0];
        let saved = crate::api(&db, &format!("/api/attachment/{}", id(f)), None)?;
        assert_eq!(saved["data"], "SG9sYQ==");
        Ok(())
    }
}
