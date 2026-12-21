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
/// Normaliza para buscar sin distinguir mayúsculas ni acentos (la ñ se
/// equipara a la n, como en los buscadores de correo habituales).
fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            other => other,
        })
        .collect()
}

/// Filtros del buscador de correo, además del texto libre de la cabecera.
#[derive(Clone, Copy, PartialEq, Default)]
struct MailFilter {
    /// Buscar en todas las carpetas (salvo la papelera) y no solo en la vista.
    everywhere: bool,
    /// 0 todo · 1 remitente · 2 asunto · 3 cuerpo · 4 adjuntos.
    field: usize,
    starred: bool,
    attachments: bool,
    /// 0 cualquier fecha · 1 hoy · 2 últimos 7 días · 3 últimos 30 · 4 este año.
    period: usize,
    /// 0 más recientes · 1 más antiguos · 2 remitente · 3 asunto.
    sort: usize,
}
impl MailFilter {
    fn active(&self) -> usize {
        self.everywhere as usize
            + (self.field != 0) as usize
            + self.starred as usize
            + self.attachments as usize
            + (self.period != 0) as usize
            + (self.sort != 0) as usize
    }
}

/// Consulta ya interpretada: términos libres y operadores `de:`, `para:`,
/// `asunto:`, `etiqueta:`, `con:adjunto`, `sin:leer`, `es:destacado`,
/// `despues:AAAA-MM-DD` y `antes:AAAA-MM-DD`. Las frases entre comillas se
/// buscan tal cual.
#[derive(Default)]
struct Query {
    terms: Vec<String>,
    from: Vec<String>,
    to: Vec<String>,
    subject: Vec<String>,
    label: Vec<String>,
    attachment: bool,
    unread: Option<bool>,
    starred: bool,
    after: Option<chrono::NaiveDate>,
    before: Option<chrono::NaiveDate>,
}
fn parse_query(raw: &str) -> Query {
    let mut query = Query::default();
    let mut rest = raw;
    while !rest.trim().is_empty() {
        rest = rest.trim_start();
        let (token, tail) = if let Some(quoted) = rest.strip_prefix('"') {
            match quoted.split_once('"') {
                Some((phrase, tail)) => (phrase.to_string(), tail),
                None => (quoted.to_string(), ""),
            }
        } else {
            match rest.split_once(char::is_whitespace) {
                Some((token, tail)) => (token.to_string(), tail),
                None => (rest.to_string(), ""),
            }
        };
        rest = tail;
        let folded = fold(&token);
        let (key, value) = match folded.split_once(':') {
            Some((key, value)) if !value.is_empty() => (key, value.to_string()),
            _ => ("", folded.clone()),
        };
        match key {
            "de" | "from" => query.from.push(value),
            "para" | "to" => query.to.push(value),
            "asunto" | "subject" => query.subject.push(value),
            "etiqueta" | "label" => query.label.push(value),
            "con" if value.starts_with("adjunt") => query.attachment = true,
            "sin" if value.starts_with("adjunt") => query.attachment = false,
            "sin" if value == "leer" => query.unread = Some(true),
            "es" | "is" => match value.as_str() {
                "noleido" | "sinleer" | "unread" => query.unread = Some(true),
                "leido" | "read" => query.unread = Some(false),
                "destacado" | "starred" => query.starred = true,
                _ => query.terms.push(folded),
            },
            "despues" | "after" | "desde" => {
                query.after = chrono::NaiveDate::parse_from_str(&value, "%Y-%m-%d").ok()
            }
            "antes" | "before" | "hasta" => {
                query.before = chrono::NaiveDate::parse_from_str(&value, "%Y-%m-%d").ok()
            }
            _ => query.terms.push(folded),
        }
    }
    query
}
fn message_date(m: &Value) -> Option<chrono::NaiveDate> {
    chrono::DateTime::parse_from_rfc3339(s(&m["date"]))
        .ok()
        .map(|t| t.with_timezone(&chrono::Local).date_naive())
}
fn contains_all(haystack: &str, needles: &[String]) -> bool {
    let haystack = fold(haystack);
    needles.iter().all(|n| haystack.contains(n))
}
/// ¿Pasa el mensaje la vista actual (carpeta o etiqueta), el texto buscado
/// y los filtros? `today` se pasa para poder probarlo sin depender del reloj.
fn message_matches(
    m: &Value,
    folder: usize,
    label: &str,
    unread_only: bool,
    query: &Query,
    filter: &MailFilter,
    today: chrono::NaiveDate,
) -> bool {
    let in_view = if filter.everywhere {
        // En todas las carpetas, pero la papelera solo se busca desde ella.
        folder == 5 || m["folder"] != "trash"
    } else {
        belongs(m, folder, label)
    };
    if !in_view
        || (unread_only && m["unread"] != true)
        || ((filter.starred || query.starred) && m["starred"] != true)
        || ((filter.attachments || query.attachment) && arr(&m["attachments"]).is_empty())
        || query.unread.is_some_and(|u| (m["unread"] == true) != u)
    {
        return false;
    }
    if !contains_all(s(&m["sender"]), &query.from)
        || !contains_all(s(&m["to"]), &query.to)
        || !contains_all(s(&m["subject"]), &query.subject)
        || !contains_all(s(&m["label"]), &query.label)
    {
        return false;
    }
    if filter.period != 0 || query.after.is_some() || query.before.is_some() {
        let Some(date) = message_date(m) else {
            return false;
        };
        let days = (today - date).num_days();
        let in_period = match filter.period {
            1 => days == 0,
            2 => (0..7).contains(&days),
            3 => (0..30).contains(&days),
            4 => {
                use chrono::Datelike;
                date.year() == today.year() && days >= 0
            }
            _ => true,
        };
        if !in_period
            || query.after.is_some_and(|after| date < after)
            || query.before.is_some_and(|before| date > before)
        {
            return false;
        }
    }
    if query.terms.is_empty() {
        return true;
    }
    let attachments = arr(&m["attachments"])
        .iter()
        .map(|f| s(&f["name"]))
        .collect::<Vec<_>>()
        .join(" ");
    let haystack = match filter.field {
        1 => format!("{} {}", s(&m["sender"]), s(&m["to"])),
        2 => s(&m["subject"]).to_string(),
        3 => s(&m["body"]).to_string(),
        4 => attachments,
        _ => format!(
            "{} {} {} {} {} {}",
            s(&m["sender"]),
            s(&m["to"]),
            s(&m["subject"]),
            s(&m["label"]),
            s(&m["body"]),
            attachments
        ),
    };
    contains_all(&haystack, &query.terms)
}
fn sort_messages(rows: &mut [&Value], sort: usize) {
    match sort {
        1 => rows.sort_by(|a, b| s(&a["date"]).cmp(s(&b["date"]))),
        2 => rows.sort_by_key(|m| fold(s(&m["sender"]))),
        3 => rows.sort_by_key(|m| fold(subject(m))),
        _ => rows.sort_by(|a, b| s(&b["date"]).cmp(s(&a["date"]))),
    }
}
fn folder_name(key: &str) -> &'static str {
    FOLDERS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, name)| *name)
        .unwrap_or("Correo")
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
    filter: MailFilter,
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
                self.filter = MailFilter::default();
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
                self.filter = MailFilter::default();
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
                self.filter.everywhere = false;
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
                self.filter.everywhere = false;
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
        let title = if self.filter.everywhere {
            "Todos los correos".to_string()
        } else if self.label.is_empty() {
            FOLDERS[self.folder].1.to_string()
        } else {
            self.label.clone()
        };
        ui.horizontal_wrapped(|ui| {
            ui.heading(&title);
            ui.add_space(12.);
            if ui.selectable_label(!self.unread, "Todos").clicked() {
                self.unread = false;
            }
            if ui.selectable_label(self.unread, "Sin leer").clicked() {
                self.unread = true;
            }
            if ui.button("Actualizar").clicked() {
                *cmd = if data["imap"] == true {
                    Command::Sync
                } else {
                    Command::Reload
                }
            }
        });
        // Barra de filtros del buscador. La selección se conserva al filtrar.
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            ui.label(Text::new("Buscar").small().color(look::muted()));
            egui::ComboBox::from_id_salt("filtro_ambito")
                .width(150.)
                .selected_text(if self.filter.everywhere {
                    "En todas las carpetas"
                } else {
                    "En esta vista"
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.filter.everywhere, false, "En esta vista");
                    ui.selectable_value(
                        &mut self.filter.everywhere,
                        true,
                        "En todas las carpetas",
                    );
                })
                .response
                .on_hover_text("Todas las carpetas no incluye la papelera");
            egui::ComboBox::from_id_salt("filtro_campo")
                .width(118.)
                .selected_text(
                    ["En todo", "Remitente", "Asunto", "Cuerpo", "Adjuntos"][self.filter.field],
                )
                .show_ui(ui, |ui| {
                    for (i, name) in ["En todo", "Remitente", "Asunto", "Cuerpo", "Adjuntos"]
                        .iter()
                        .enumerate()
                    {
                        ui.selectable_value(&mut self.filter.field, i, *name);
                    }
                })
                .response
                .on_hover_text("Dónde se busca el texto de la cabecera");
            egui::ComboBox::from_id_salt("filtro_fecha")
                .width(128.)
                .selected_text(
                    [
                        "Cualquier fecha",
                        "Hoy",
                        "Últimos 7 días",
                        "Últimos 30 días",
                        "Este año",
                    ][self.filter.period],
                )
                .show_ui(ui, |ui| {
                    for (i, name) in [
                        "Cualquier fecha",
                        "Hoy",
                        "Últimos 7 días",
                        "Últimos 30 días",
                        "Este año",
                    ]
                    .iter()
                    .enumerate()
                    {
                        ui.selectable_value(&mut self.filter.period, i, *name);
                    }
                });
            egui::ComboBox::from_id_salt("filtro_orden")
                .width(132.)
                .selected_text(
                    [
                        "Más recientes",
                        "Más antiguos",
                        "Por remitente",
                        "Por asunto",
                    ][self.filter.sort],
                )
                .show_ui(ui, |ui| {
                    for (i, name) in [
                        "Más recientes",
                        "Más antiguos",
                        "Por remitente",
                        "Por asunto",
                    ]
                    .iter()
                    .enumerate()
                    {
                        ui.selectable_value(&mut self.filter.sort, i, *name);
                    }
                })
                .response
                .on_hover_text("Orden de los resultados");
            if ui
                .selectable_label(self.filter.starred, "★ Destacados")
                .clicked()
            {
                self.filter.starred = !self.filter.starred;
            }
            if ui
                .selectable_label(self.filter.attachments, "Con adjuntos")
                .clicked()
            {
                self.filter.attachments = !self.filter.attachments;
            }
            if self.filter.active() > 0 || self.unread {
                if ui
                    .small_button("Limpiar filtros")
                    .on_hover_text("Quita los filtros; el texto buscado se queda")
                    .clicked()
                {
                    self.filter = MailFilter::default();
                    self.unread = false;
                }
            }
        });
        let query = parse_query(&self.query);
        let today = chrono::Local::now().date_naive();
        let mut rows: Vec<_> = arr(&data["messages"])
            .iter()
            .filter(|m| {
                message_matches(
                    m,
                    self.folder,
                    &self.label,
                    self.unread,
                    &query,
                    &self.filter,
                    today,
                )
            })
            .collect();
        sort_messages(&mut rows, self.filter.sort);
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            let visible_checked = rows
                .iter()
                .filter(|m| self.checked.contains(&id(m)))
                .count();
            let mut all = !rows.is_empty() && visible_checked == rows.len();
            if ui
                .checkbox(&mut all, "")
                .on_hover_text("Seleccionar los mensajes de esta vista")
                .changed()
            {
                for m in &rows {
                    if all {
                        self.checked.insert(id(m));
                    } else {
                        self.checked.remove(&id(m));
                    }
                }
            }
            if self.checked.is_empty() {
                let active = self.filter.active() + self.unread as usize;
                ui.label(
                    Text::new(format!(
                        "{} {}{}",
                        rows.len(),
                        if rows.len() == 1 {
                            "mensaje"
                        } else {
                            "mensajes"
                        },
                        if active > 0 {
                            format!(
                                " · {active} {}",
                                if active == 1 {
                                    "filtro activo"
                                } else {
                                    "filtros activos"
                                }
                            )
                        } else {
                            String::new()
                        }
                    ))
                    .color(look::muted()),
                );
                if !self.query.is_empty() {
                    ui.label(
                        Text::new("Operadores: de: asunto: etiqueta: con:adjunto sin:leer es:destacado despues:2026-01-01")
                            .small()
                            .color(look::muted()),
                    );
                }
            } else {
                ui.label(if visible_checked == self.checked.len() {
                    format!("{} seleccionados", self.checked.len())
                } else {
                    format!(
                        "{} seleccionados · {} en esta vista",
                        self.checked.len(),
                        visible_checked
                    )
                });
                let mark = rows
                    .iter()
                    .any(|m| self.checked.contains(&id(m)) && m["unread"] == true);
                self.toolbar(ui, labels, mark, cmd);
            }
        });
        ui.separator();
        if rows.is_empty() {
            let searching = !self.query.is_empty()
                || self.filter.active() > 0
                || self.unread
                || !self.label.is_empty();
            ui.add_space(44.);
            let mut clear = false;
            ui.vertical_centered(|ui| {
                if self.folder == 0 && !searching {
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
                } else if searching {
                    ui.heading("Sin resultados");
                    ui.label(
                        Text::new(
                            "Ningún mensaje pasa la búsqueda y los filtros actuales. Prueba en todas las carpetas o quita algún filtro.",
                        )
                        .color(look::muted()),
                    );
                    ui.add_space(8.);
                    clear = ui.button("Limpiar filtros").clicked();
                } else {
                    ui.label("No hay mensajes en esta vista.");
                }
            });
            if clear {
                self.filter = MailFilter::default();
                self.unread = false;
            }
            return;
        }
        ScrollArea::vertical()
            .id_salt((
                "lista_correo",
                self.folder,
                &self.label,
                self.unread,
                &self.query,
                self.filter.everywhere,
                self.filter.field,
                self.filter.starred,
                self.filter.attachments,
                self.filter.period,
                self.filter.sort,
            ))
            .show_rows(ui, 62., rows.len(), |ui, range| {
                for i in range {
                    let m = rows[i];
                    let key = id(m);
                    let folder_tag = self
                        .filter
                        .everywhere
                        .then(|| folder_name(s(&m["folder"])));
                    match row(
                        ui,
                        m,
                        s(&data["me"]),
                        self.checked.contains(&key),
                        folder_tag,
                    ) {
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

fn row(ui: &mut Ui, m: &Value, me: &str, checked: bool, folder_tag: Option<&str>) -> Option<u8> {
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
        let tag = folder_tag.unwrap_or_else(|| s(&m["label"]));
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
    #[test]
    fn buscador_con_filtros_y_operadores() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let mail = json!({
            "sender":"María Ñúñez <maria@example.org>","to":"hugo@local",
            "subject":"Examen de catalán","body":"El examen es el lunes en Lleida",
            "date":"2026-12-20T10:00:00+01:00","folder":"archive",
            "starred":true,"unread":true,"label":"Estudios",
            "attachments":[{"name":"temario.pdf","size":10}]
        });
        let plain = MailFilter::default();
        let matches = |raw: &str, filter: &MailFilter| {
            message_matches(&mail, 0, "", false, &parse_query(raw), filter, today)
        };
        // En Recibidos no sale (está archivado); en todas las carpetas, sí.
        assert!(!matches("examen", &plain));
        let everywhere = MailFilter {
            everywhere: true,
            ..plain
        };
        assert!(matches("examen", &everywhere));
        // Sin acentos y con frase exacta.
        assert!(matches("catalan \"es el lunes\"", &everywhere));
        assert!(!matches("\"lunes es el\"", &everywhere));
        // Operadores.
        assert!(matches(
            "de:maria asunto:examen etiqueta:estudios con:adjunto sin:leer es:destacado",
            &everywhere
        ));
        assert!(!matches("de:alex", &everywhere));
        assert!(matches("despues:2026-12-01 antes:2026-12-31", &everywhere));
        assert!(!matches("despues:2026-12-21", &everywhere));
        // Campo limitado: «lleida» está en el cuerpo, no en el asunto.
        let subject_only = MailFilter {
            field: 2,
            ..everywhere
        };
        assert!(!matches("lleida", &subject_only));
        assert!(matches("examen", &subject_only));
        let attachments_only = MailFilter {
            field: 4,
            ..everywhere
        };
        assert!(matches("temario", &attachments_only));
        // Periodo: el correo es de ayer.
        for (period, expected) in [(1, false), (2, true), (3, true), (4, true)] {
            let filter = MailFilter {
                period,
                ..everywhere
            };
            assert_eq!(matches("", &filter), expected, "periodo {period}");
        }
        // La papelera no entra en «todas las carpetas» salvo desde ella.
        let mut trashed = mail.clone();
        trashed["folder"] = json!("trash");
        assert!(!message_matches(
            &trashed,
            0,
            "",
            false,
            &parse_query(""),
            &everywhere,
            today
        ));
        assert!(message_matches(
            &trashed,
            5,
            "",
            false,
            &parse_query(""),
            &everywhere,
            today
        ));
    }
    #[test]
    fn orden_de_resultados() {
        let a = json!({"sender":"Zoe","subject":"B","date":"2026-12-01T10:00:00+01:00"});
        let b = json!({"sender":"Álex","subject":"A","date":"2026-12-20T10:00:00+01:00"});
        let mut rows = vec![&a, &b];
        sort_messages(&mut rows, 0);
        assert_eq!(s(&rows[0]["sender"]), "Álex");
        sort_messages(&mut rows, 1);
        assert_eq!(s(&rows[0]["sender"]), "Zoe");
        sort_messages(&mut rows, 2);
        assert_eq!(s(&rows[0]["sender"]), "Álex");
        sort_messages(&mut rows, 3);
        assert_eq!(s(&rows[0]["subject"]), "A");
    }
}
