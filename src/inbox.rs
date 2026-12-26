use crate::look;
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use eframe::egui::{self, Button, Color32 as Color, RichText as Text, ScrollArea, TextEdit, Ui};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

const BLUE: Color = Color::from_rgb(36, 92, 229);
const FOLDERS: [(&str, &str); 9] = [
    ("inbox", "Recibidos"),
    ("star", "Destacados"),
    ("sent", "Enviados"),
    ("draft", "Borradores"),
    ("archive", "Archivados"),
    ("spam", "Spam"),
    ("snoozed", "Pospuestos"),
    ("scheduled", "Programados"),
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
    let response=ui.add_sized(
        [width, 36.],
        Button::new(Text::new(title).color(Color::WHITE).strong().size(15.))
            .fill(BLUE)
            .corner_radius(18),
    );
    response.clicked()
}
fn attachment_actions(ui:&mut Ui,f:&Value,cmd:&mut Command){
    if ui.button("Vista previa").on_hover_text("Vista previa segura").clicked(){*cmd=Command::Preview(id(f));}
    if look::action(ui,"Guardar").clicked(){*cmd=Command::Download(id(f));}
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
    custom: &str,
    unread_only: bool,
    query: &Query,
    filter: &MailFilter,
    today: chrono::NaiveDate,
) -> bool {
    let in_view = if filter.everywhere {
        // En todas las carpetas, pero la papelera solo se busca desde ella.
        FOLDERS[folder].0 == "trash" || m["folder"] != "trash"
    } else {
        belongs_custom(m, folder, label, custom)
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
fn folder_name(key: &str) -> &str {
    if let Some(custom) = key.strip_prefix("custom:") {
        return custom;
    }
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
    owner: String,
    to: String,
    cc: String,
    bcc: String,
    subject: String,
    body: String,
    files: Vec<Value>,
    in_reply_to: String,
    refs: String,
    preview: bool,
    schedule_text: String,
    editor: Option<crate::editor::Editor>,
    copies: bool,
    link: String,
    dirty_since: Option<Instant>,
    last_saved: Option<Instant>,
}

fn email_of(raw: &str) -> String {
    crate::mail::addresses(raw)
        .first()
        .map(|(_, email)| email.clone())
        .unwrap_or_else(|| raw.trim().to_ascii_lowercase())
}

fn join_addresses(values: impl IntoIterator<Item = String>, exclude: &str) -> String {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for value in values {
        for (_, email) in crate::mail::addresses(&value) {
            if email != exclude && seen.insert(email.clone()) {
                out.push(email);
            }
        }
    }
    out.join(", ")
}

impl Draft {
    fn new(data: &Value) -> Self {
        let owner = if data["me"] == "*" {
            arr(&data["accounts"])
                .first()
                .map(|value| s(value).to_owned())
                .unwrap_or_default()
        } else {
            s(&data["me"]).to_owned()
        };
        let signature = s(&data["settings"]["signature"]);
        Self {
            owner,
            body: if signature.is_empty() {
                String::new()
            } else {
                format!("\n\n-- \n{signature}")
            },
            ..Default::default()
        }
    }

    fn edit(m: &Value) -> Self {
        Self {
            current: Some(id(m)),
            owner: s(&m["owner"]).into(),
            to: s(&m["to"]).into(),
            cc: s(&m["cc"]).into(),
            bcc: s(&m["bcc"]).into(),
            subject: s(&m["subject"]).into(),
            body: s(&m["body"]).into(),
            files: arr(&m["attachments"]).to_vec(),
            in_reply_to: s(&m["in_reply_to"]).into(),
            refs: s(&m["refs"]).into(),
            schedule_text: s(&m["scheduled_at"]).into(),
            ..Default::default()
        }
    }

    fn reply(m: &Value, me: &str, mode: u8) -> Self {
        // 0 responder · 1 responder a todos · 2 reenviar
        let sender = s(&m["sender"]);
        let reply_target = if s(&m["reply_to"]).is_empty() {
            sender
        } else {
            s(&m["reply_to"])
        };
        let owner = s(&m["owner"]);
        let owner = if owner.is_empty() { me } else { owner };
        let (to, cc) = match mode {
            2 => (String::new(), String::new()),
            1 => (
                email_of(reply_target),
                join_addresses(
                    [s(&m["to"]).to_owned(), s(&m["cc"]).to_owned()],
                    owner,
                ),
            ),
            _ => {
                if email_of(sender) == owner {
                    (s(&m["to"]).to_owned(), String::new())
                } else {
                    (email_of(reply_target), String::new())
                }
            }
        };
        let prefix = if mode == 2 { "Fwd" } else { "Re" };
        let subject = if subject(m)
            .to_ascii_lowercase()
            .starts_with(&format!("{}:", prefix.to_ascii_lowercase()))
        {
            subject(m).to_owned()
        } else {
            format!("{prefix}: {}", subject(m))
        };
        let refs = [s(&m["refs"]), s(&m["message_id"])]
            .into_iter()
            .filter(|value| !value.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        Self {
            owner: owner.to_owned(),
            to,
            cc,
            subject,
            body: format!(
                "\n\nEl {}, {} escribió:\n> {}",
                stamp(&m["date"], true),
                sender,
                s(&m["body"]).replace('\n', "\n> ")
            ),
            files: if mode == 2 {
                arr(&m["attachments"]).to_vec()
            } else {
                vec![]
            },
            in_reply_to: if mode == 2 {
                String::new()
            } else {
                s(&m["message_id"]).into()
            },
            refs: if mode == 2 { String::new() } else { refs },
            ..Default::default()
        }
    }

    fn payload(&self) -> Value {
        json!({
            "id":self.current,"owner":self.owner,"to":self.to,"cc":self.cc,"bcc":self.bcc,
            "subject":self.subject,"body":self.body,"visual_html":self.editor.as_ref().map(|e|e.safe_html()),"attachments":self.files,
            "in_reply_to":self.in_reply_to,"refs":self.refs
        })
    }

    fn mark_dirty(&mut self) {
        if self.dirty_since.is_none() {
            self.dirty_since = Some(Instant::now());
        }
    }

    fn prepare_editor(&mut self, db: &Connection) {
        if self.editor.is_some() { return; }
        let stored = self.current.and_then(|id| crate::mail::read_mime(db,&self.owner,id).ok().flatten().flatten());
        self.editor = Some(stored.as_deref().map(crate::editor::Editor::new)
            .filter(|e| e.text() == self.body)
            .unwrap_or_else(|| {
                let mut e = crate::editor::Editor::new("");
                e.insert_at_cursor(&self.body);
                e.select_range(0..0);
                e
            }));
        self.copies = !self.cc.is_empty() || !self.bcc.is_empty();
    }

    fn recipient_field(
        &mut self,
        ui: &mut Ui,
        label: &str,
        which: u8,
        data: &Value,
    ) -> bool {
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.add_sized([48.,34.], egui::Label::new(Text::new(label).color(look::muted())));
            let value = match which {
                0 => &mut self.to,
                1 => &mut self.cc,
                _ => &mut self.bcc,
            };
            let response = ui.add(
                TextEdit::singleline(value)
                    .margin(egui::Margin::symmetric(12,9)).hint_text("Nombre o correo electrónico")
                    .desired_width((ui.available_width() - 24.).max(60.)),
            );
            changed = response.changed();
            if response.has_focus() {
                let token = value
                    .rsplit([',', ';'])
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase();
                if token.len() >= 2 {
                    let suggestions: Vec<_> = arr(&data["contacts"])
                        .iter()
                        .filter(|contact| {
                            s(&contact["email"]).contains(&token)
                                || s(&contact["name"]).to_ascii_lowercase().contains(&token)
                        })
                        .take(6)
                        .cloned()
                        .collect();
                    if !suggestions.is_empty() {
                        ui.menu_button("Contactos", |ui| {
                            for contact in suggestions {
                                let label = if s(&contact["name"]).is_empty() {
                                    s(&contact["email"]).to_owned()
                                } else {
                                    format!(
                                        "{} <{}>",
                                        s(&contact["name"]),
                                        s(&contact["email"])
                                    )
                                };
                                if ui.button(label).clicked() {
                                    let prefix = value
                                        .rsplit_once([',', ';'])
                                        .map(|(head, _)| format!("{head}, "))
                                        .unwrap_or_default();
                                    *value = format!("{prefix}{}", s(&contact["email"]));
                                    changed = true;
                                    ui.close_menu();
                                }
                            }
                        });
                    }
                }
            }
        });
        changed
    }

    fn render(&mut self, ui: &mut Ui, data: &Value, notice: &mut String) -> Command {
        let mut cmd = Command::None;
        ui.spacing_mut().item_spacing = egui::vec2(10., 10.);
        ui.horizontal_wrapped(|ui| {
            ui.heading(if self.current.is_some() {"Editar borrador"} else {"Nuevo mensaje"});
            if self.dirty_since.is_some() || self.current.is_some() {
                ui.label(Text::new(if self.dirty_since.is_some() {"Guardando…"} else {"Guardado"}).small().color(look::muted()));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add_sized([48.,34.], egui::Label::new(Text::new("De").color(look::muted())));
            egui::ComboBox::from_id_salt("cuenta_redaccion")
                .width(240.).selected_text(&self.owner)
                .show_ui(ui, |ui| {
                    for account in arr(&data["accounts"]) {
                        ui.selectable_value(&mut self.owner, s(account).to_owned(), s(account));
                    }
                });
            if data["smtp"] != true { ui.small("Solo correo @local"); }
            if ui.selectable_label(self.copies, "CC / CCO").clicked() { self.copies = !self.copies; }
        });
        for (i,label) in ["Para","CC","CCO"].iter().enumerate() {
            if i>0 && !self.copies && self.cc.is_empty() && self.bcc.is_empty() { break; }
            if self.recipient_field(ui,label,i as u8,data) { self.mark_dirty(); }
        }
        if ui.add(TextEdit::singleline(&mut self.subject).hint_text("Asunto")
            .font(egui::FontId::proportional(18.)).margin(egui::Margin::symmetric(14,10))
            .desired_width(f32::INFINITY)).changed() { self.mark_dirty(); }

        let editor = self.editor.as_mut().unwrap();
        let mut changed = false;
        egui::Frame::new().fill(look::panel()).corner_radius(14).inner_margin(12).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.;
                ui.add_enabled_ui(!self.preview, |ui| {
                    changed |= editor.mail_controls(ui,&mut self.link);
                    ui.separator();
                    ui.menu_button("Plantilla", |ui| {
                        let templates = arr(&data["templates"]);
                        if templates.is_empty() { ui.label("Crea plantillas en Ajustes de correo."); }
                        for template in templates {
                            if ui.button(s(&template["name"])).clicked() {
                                if self.subject.is_empty() { self.subject = s(&template["subject"]).into(); }
                                changed |= editor.replace_range(0..0,&format!("{}\n",s(&template["body"])));
                                ui.close_menu();
                            }
                        }
                    });
                    if ui.button("Firma").clicked() {
                        let signature = s(&data["settings"]["signature"]);
                        if signature.is_empty() { *notice = "Define tu firma en Ajustes de correo.".into(); }
                        else if !self.body.contains(signature) {
                            let end = editor.char_count();
                            changed |= editor.replace_range(end..end,&format!("\n\n-- \n{signature}"));
                        }
                    }
                });
                ui.toggle_value(&mut self.preview, "Vista previa");
            });
            ui.separator();
            let height = (ui.available_height()-if self.files.is_empty() {85.} else {145.}).max(160.);
            ScrollArea::vertical().id_salt("texto_mensaje")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .max_height(height).auto_shrink([false,false]).show(ui, |ui| {
                    if self.preview { crate::mailview::show(ui,&editor.safe_html()); }
                    else {
                        if self.body.is_empty() && !editor.focused(ui) && !changed {
                            ui.painter().text(ui.cursor().min,egui::Align2::LEFT_TOP,"Escribe tu mensaje…",egui::FontId::proportional(17.),look::muted());
                        }
                        changed |= editor.body(ui,(height/19.).ceil() as usize,None);
                    }
                });
        });
        if changed { self.body = editor.text(); self.mark_dirty(); }
        if !self.files.is_empty() {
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
            self.mark_dirty();
        }
        }
        ui.horizontal_wrapped(|ui| {
            if action(ui, "Enviar", 116.) {
                cmd = Command::Submit(false)
            }
            ui.menu_button("Enviar más tarde", |ui| {
                for (label, hours) in [
                    ("En 1 hora", 1),
                    ("Esta tarde (18:00)", -18),
                    ("Mañana (9:00)", -9),
                    ("En 1 semana", 24 * 7),
                ] {
                    if ui.button(label).clicked() {
                        let when = if hours > 0 {
                            chrono::Utc::now() + chrono::Duration::hours(hours)
                        } else {
                            let hour = (-hours) as u32;
                            let today = chrono::Local::now().date_naive();
                            let mut date = today;
                            let mut candidate = date
                                .and_hms_opt(hour, 0, 0)
                                .unwrap()
                                .and_local_timezone(chrono::Local)
                                .unwrap();
                            if candidate <= chrono::Local::now() {
                                date += chrono::Duration::days(1);
                                candidate = date
                                    .and_hms_opt(hour, 0, 0)
                                    .unwrap()
                                    .and_local_timezone(chrono::Local)
                                    .unwrap();
                            }
                            candidate.with_timezone(&chrono::Utc)
                        };
                        cmd = Command::Schedule(when.to_rfc3339());
                        ui.close_menu();
                    }
                }
                ui.separator();
                ui.label("Fecha y hora (AAAA-MM-DD HH:MM)");
                ui.add(TextEdit::singleline(&mut self.schedule_text).desired_width(180.));
                if ui.button("Programar").clicked() {
                    match chrono::NaiveDateTime::parse_from_str(
                        self.schedule_text.trim(),
                        "%Y-%m-%d %H:%M",
                    ) {
                        Ok(local) => {
                            let when = local
                                .and_local_timezone(chrono::Local)
                                .single()
                                .map(|value| value.with_timezone(&chrono::Utc));
                            if let Some(when) = when {
                                cmd = Command::Schedule(when.to_rfc3339());
                            } else {
                                *notice = "Esa hora local es ambigua o no existe.".into();
                            }
                        }
                        Err(_) => *notice = "Usa el formato AAAA-MM-DD HH:MM.".into(),
                    }
                    ui.close_menu();
                }
            });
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
                                self.files.push(f);
                                self.mark_dirty();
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
            ui.label(
                Text::new("Ctrl+Enter para enviar")
                    .small()
                    .color(look::muted()),
            );
        });
        cmd
    }
}

#[derive(Default)]
enum Command {
    #[default]
    None,
    Empty(Value),
    CancelMove(Value),
    Import,
    Sync,
    Account(String),
    Update(Value),
    Open(i64),
    Download(i64),
    Preview(i64),
    Export(i64),
    Submit(bool),
    Schedule(String),
    Discard,
    Api(String, Value),
    Compose,
}

#[derive(Default)]
struct MailForms {
    display_name: String,
    signature: String,
    reply_to: String,
    rule_name: String,
    rule_field: String,
    rule_operator: String,
    rule_pattern: String,
    rule_action: String,
    rule_value: String,
    template_name: String,
    template_subject: String,
    template_body: String,
    contact_name: String,
    contact_email: String,
    trusted_sender: String,
    folder_name: String,
    search_name: String,
    search_query: String,
    loaded: bool,
}

#[derive(Default)]
pub struct Inbox {
    pub sync_status: std::collections::BTreeMap<String, String>,
    pub force_sync: Option<String>,
    data: Option<Arc<Value>>,
    folder: usize,
    custom_folder: String,
    label: String,
    opened: Option<i64>,
    checked: BTreeSet<i64>,
    draft: Option<Draft>,
    query: String,
    unread: bool,
    filter: MailFilter,
    filters_open: bool,
    pub setup_request: Option<String>,
    new_label: String,
    mime: Option<Option<String>>,
    plain: bool,
    empty_request: Option<Value>,
    review_move: Option<Value>,
    attempted_html: Option<i64>,
    recovery: Option<(i64, std::sync::mpsc::Receiver<Option<bool>>)>,
    settings_open: bool,
    forms: MailForms,
    expanded_threads: HashSet<String>,
    cursor_id: Option<i64>,
    visible_ids: Vec<i64>,
    preview: Option<Value>,
    undo_send: Option<(i64, Instant)>,
    pub compose_request: bool,
    pub focus_search_request: bool,
    pub unread_total: usize,
    pub notifications_enabled: bool,
    pub tray_enabled: bool,
    pub close_to_tray: bool,
    pub settings_loaded: bool,
    unified_applied: bool,
    pending_account_switch: bool,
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
    fn owner_of(&self, id: i64) -> String {
        self.data
            .as_ref()
            .and_then(|data| {
                arr(&data["messages"])
                    .iter()
                    .find(|message| self::id(message) == id)
                    .map(|message| s(&message["owner"]).to_owned())
            })
            .unwrap_or_default()
    }

    fn run(&mut self, db: &Connection, cmd: Command, notice: &mut String) -> Result<()> {
        let post = |path: &str, obj: Value| crate::api(db, path, Some(obj));
        match cmd {
            Command::None => return Ok(()),
            Command::Empty(request) => {
                let report=post("/api/update",request.clone())?;
                let count=report["count"].as_i64().unwrap_or_default();
                let skipped=report["skipped"].as_i64().unwrap_or_default();
                *notice=if request["empty_folder"]=="spam" {
                    format!("Movidos a la papelera: {count}")
                } else {format!("Eliminados de la papelera local: {count}")};
                if skipped>0 {notice.push_str(&format!(" · Sin modificar: {skipped}. Sincroniza antes de volver a intentarlo."));}
                self.force_sync=Some(s(&request["owner"]).to_owned());
                self.reset();
                self.cursor_id=None;
            }
            Command::CancelMove(item) => {
                crate::mail::cancel_move(db,&item)?;
                *notice="Reintento cancelado. No se ha borrado ningún correo.".into();
            }
            Command::Compose => {
                if let Some(data) = self.data.clone() {
                    self.draft = Some(Draft::new(&data));
                }
                return Ok(());
            }
            Command::Account(me) => {
                post("/api/account", json!({"me":me}))?;
                self.folder = 0;
                self.custom_folder.clear();
                self.label.clear();
                self.unread = false;
                self.filter = MailFilter::default();
                self.forms.loaded = false;
                self.reset();
            }
            Command::Update(mut fields) => {
                if !fields["ids"].is_array() {
                    fields["ids"] = if let Some(i) = self.opened {
                        json!([i])
                    } else if !self.checked.is_empty() {
                        json!(self.checked)
                    } else if let Some(i) = self.cursor_id {
                        json!([i])
                    } else {
                        json!([])
                    };
                }
                post("/api/update", fields.clone())?;
                self.force_sync = Some(
                    self.data
                        .as_ref()
                        .map(|data| s(&data["me"]).to_owned())
                        .unwrap_or_default(),
                );
                if !fields["starred"].is_boolean() && !fields["unread"].is_boolean() {
                    self.reset();
                    self.new_label.clear();
                }
            }
            Command::Open(i) => {
                post("/api/update", json!({"ids":[i],"unread":false}))?;
                let owner = self.owner_of(i);
                self.mime = crate::mail::read_mime(db, &owner, i)?;
                self.plain = false;
                self.opened = Some(i);
                self.attempted_html = None;
                self.cursor_id = Some(i);
                self.checked.clear();
                self.force_sync = Some(owner);
            }
            Command::Submit(save) => {
                let Some(draft) = &self.draft else {
                    return Ok(());
                };
                let mut payload = draft.payload();
                let undo = self
                    .data
                    .as_ref()
                    .and_then(|data| data["settings"]["undo_seconds"].as_i64())
                    .unwrap_or(10);
                if !save && undo > 0 {
                    payload["delay_seconds"] = json!(undo);
                }
                let result = post(
                    if save { "/api/draft" } else { "/api/send" },
                    payload,
                )?;
                if save {
                    if let Some(draft) = &mut self.draft {
                        draft.current = result["id"].as_i64();
                        draft.dirty_since = None;
                        draft.last_saved = Some(Instant::now());
                    }
                } else if result["scheduled"] == true {
                    let id = result["id"].as_i64().unwrap_or_default();
                    self.undo_send = Some((id, Instant::now() + Duration::from_secs(undo as u64)));
                    *notice = format!("Enviando en {undo} s. Puedes deshacerlo abajo.");
                    self.draft = None;
                    self.reset();
                } else {
                    *notice = "Mensaje enviado".into();
                    self.draft = None;
                    self.reset();
                }
                self.force_sync = Some(
                    self.data
                        .as_ref()
                        .map(|data| s(&data["me"]).to_owned())
                        .unwrap_or_default(),
                );
            }
            Command::Schedule(when) => {
                let Some(draft) = &self.draft else {
                    return Ok(());
                };
                let mut payload = draft.payload();
                payload["scheduled_at"] = json!(when);
                post("/api/send", payload)?;
                *notice = "Mensaje programado".into();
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
            Command::Preview(i) => {
                self.preview = Some(crate::api(
                    db,
                    &format!("/api/attachment-preview/{i}"),
                    None,
                )?);
                return Ok(());
            }
            Command::Export(i) => {
                let f = crate::api(db, &format!("/api/message-eml/{i}"), None)?;
                let name = s(&f["name"])
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or("correo.eml")
                    .to_owned();
                if let Some(path) = rfd::FileDialog::new().set_file_name(name).save_file() {
                    fs::write(path, STANDARD.decode(s(&f["data"]))?)?;
                    *notice = "Correo exportado en formato EML".into();
                }
                return Ok(());
            }
            Command::Api(path, payload) => {
                post(&path, payload)?;
                self.forms.loaded = false;
                *notice = "Ajustes de correo guardados".into();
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
                self.custom_folder.clear();
                self.label.clear();
                self.unread = false;
                self.filter = MailFilter::default();
                self.reset();
            }
            Command::Sync => {
                self.force_sync = Some("*".into());
                self.data=None;
                return Ok(());
            }
        }
        self.data = None;
        Ok(())
    }
    fn sidebar(&mut self, ui: &mut Ui, data: &Value, labels: &BTreeSet<&str>, cmd: &mut Command) {
        let msgs = arr(&data["messages"]);
        if action(ui, "+  Redactar", ui.available_width()) {
            self.draft = Some(Draft::new(data));
        }
        ui.add_space(12.);
        for (i, (key, name)) in FOLDERS.iter().enumerate() {
            let count = msgs
                .iter()
                .filter(|m| {
                    belongs(m, i, "")
                        && (matches!(*key, "draft" | "scheduled" | "snoozed")
                            || m["unread"] == true)
                })
                .count();
            let active = self.folder == i && self.label.is_empty() && self.custom_folder.is_empty();
            if side_entry(ui, name, active, look::ink(), Some((i.min(5), count))) {
                self.folder = i;
                self.custom_folder.clear();
                self.label.clear();
                self.unread = false;
                self.filter.everywhere = false;
                self.reset();
            }
        }
        let custom: Vec<_> = arr(&data["folders"])
            .iter()
            .filter(|folder| s(&folder["local"]).starts_with("custom:"))
            .cloned()
            .collect();
        if !custom.is_empty() {
            ui.add_space(12.);
            ui.separator();
            ui.label(
                Text::new("CARPETAS DEL SERVIDOR")
                    .size(11.)
                    .strong()
                    .color(look::muted()),
            );
            for folder in custom {
                let local = s(&folder["local"]).to_owned();
                let count = msgs
                    .iter()
                    .filter(|m| s(&m["folder"]) == local && m["unread"] == true)
                    .count();
                if side_entry(
                    ui,
                    folder_name(&local),
                    self.custom_folder == local,
                    look::ink(),
                    Some((4, count)),
                ) {
                    self.custom_folder = local;
                    self.label.clear();
                    self.unread = false;
                    self.filter.everywhere = false;
                    self.reset();
                }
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
                self.custom_folder.clear();
                self.unread = false;
                self.filter.everywhere = false;
                self.reset();
            }
        }
        let saved = arr(&data["saved_searches"]);
        if !saved.is_empty() {
            ui.add_space(12.);
            ui.separator();
            ui.label(
                Text::new("BÚSQUEDAS GUARDADAS")
                    .size(11.)
                    .strong()
                    .color(look::muted()),
            );
            for search in saved {
                if ui.button(s(&search["name"])).clicked() {
                    self.query = s(&search["query"]).to_ascii_lowercase();
                    self.filter.everywhere = true;
                    self.reset();
                }
            }
        }
        ui.add_space(12.);
        ui.separator();
        if ui.button("Ajustes de correo").clicked() {
            self.settings_open = true;
            self.forms.loaded = false;
        }
        if ui.button("Importar EML o MBOX").clicked() {
            *cmd = Command::Import
        }
        ui.add_space(10.);
        ui.label(Text::new("CUENTA").size(11.).strong().color(look::muted()));
        let selected = if data["me"] == "*" {
            "Todas las cuentas"
        } else {
            s(&data["me"])
        };
        egui::ComboBox::from_id_salt("perfil_correo")
            .width(ui.available_width())
            .selected_text(selected)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(data["me"] == "*", "Todas las cuentas")
                    .clicked()
                {
                    *cmd = Command::Account("*".into());
                }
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
            let info = if data["me"] == "*" {
                self.sync_status
                    .values()
                    .next()
                    .map(String::as_str)
                    .unwrap_or("Sincronizando cuentas…")
            } else {
                self.sync_status
                    .get(s(&data["me"]))
                    .map(String::as_str)
                    .unwrap_or("Preparando IMAP…")
            };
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
                .on_hover_text("Carpetas, banderas y cambios se sincronizan cada 2 minutos");
            });
        }
        if data["outbox_pending"].as_i64().unwrap_or_default() > 0 {
            let n=data["outbox_pending"].as_i64().unwrap_or_default();
            ui.small(if n==1 {"1 cambio pendiente".to_owned()} else {format!("{n} cambios pendientes")});
        }
        if !data["stuck_move"].is_null() {
            if ui.button("Revisar movimiento").clicked(){self.review_move=Some(data["stuck_move"].clone());}
        } else if !s(&data["last_failure"]).is_empty() {
            ui.small(s(&data["last_failure"]));
        }
        if let Some(item)=self.review_move.clone() {
            let mut open=true;
            egui::Window::new("Movimiento pendiente").open(&mut open).collapsible(false).default_width(400.).show(ui.ctx(),|ui|{
                ui.strong(s(&item["subject"]));
                ui.label(s(&item["owner"]));
                ui.label("Brisa no ha podido identificar con seguridad el mensaje en el servidor.");
                ui.label("Si cancelas el reintento, Brisa dejará de intentar moverlo. No se eliminará ningún correo. La carpeta del servidor puede ser distinta de la local.");
                ui.horizontal_wrapped(|ui|{
                    if ui.button("Reintentar").clicked(){*cmd=Command::Sync;self.review_move=None;}
                    if ui.button("Cancelar este reintento").clicked(){*cmd=Command::CancelMove(item.clone());self.review_move=None;}
                });
            });
            if !open {self.review_move=None;}
        }
        if ui.button("+ Añadir correo").clicked() {
            self.setup_request = Some(String::new());
        }
        let email = s(&data["me"]);
        if email != "*"
            && !email.ends_with("@local")
            && data["imap"] != true
            && ui.button("Conectar cuenta").clicked()
        {
            self.setup_request = Some(email.to_owned());
        }
    }
    fn toolbar(
        &mut self,
        ui: &mut Ui,
        data: &Value,
        labels: &BTreeSet<&str>,
        mark_read: bool,
        cmd: &mut Command,
    ) {
        if self.opened.is_none() && ui.button("Archivar").on_hover_text("E").clicked() {
            *cmd = Command::Update(json!({"folder":"archive"}))
        }
        if self.opened.is_none_or(|mid| !arr(&data["messages"]).iter().any(|m|id(m)==mid && (m["folder"]=="trash" || m["folder"]=="spam"))) && ui.button("A Recibidos").clicked() {
            *cmd = Command::Update(json!({"folder":"inbox"}))
        }
        if self.opened.is_none_or(|mid| !arr(&data["messages"]).iter().any(|m|id(m)==mid && m["folder"]=="spam")) && ui.button("Spam").clicked() {
            *cmd = Command::Update(json!({"folder":"spam"}))
        }
        if ui
            .button(if mark_read {
                "Marcar leído"
            } else {
                "Marcar sin leer"
            })
            .on_hover_text("U")
            .clicked()
        {
            *cmd = Command::Update(json!({"unread":!mark_read}))
        }
        ui.menu_button("Posponer", |ui| {
            for (label, hours) in [
                ("1 hora", 1),
                ("Esta tarde", 6),
                ("Mañana", 24),
                ("La semana que viene", 24 * 7),
            ] {
                if ui.button(label).clicked() {
                    *cmd = Command::Update(json!({
                        "folder":"snoozed",
                        "snoozed_until":(chrono::Utc::now()+chrono::Duration::hours(hours)).to_rfc3339()
                    }));
                    ui.close_menu();
                }
            }
        });
        ui.menu_button("Recordarme", |ui| {
            ui.label("Si no hay respuesta en…");
            for (label, days) in [("1 día", 1), ("3 días", 3), ("1 semana", 7)] {
                if ui.button(label).clicked() {
                    *cmd = Command::Update(json!({
                        "reminder_at":(chrono::Utc::now()+chrono::Duration::days(days)).to_rfc3339()
                    }));
                    ui.close_menu();
                }
            }
            if ui.button("Quitar recordatorio").clicked() {
                *cmd = Command::Update(json!({"reminder_at":""}));
                ui.close_menu();
            }
        });
        ui.menu_button("Mover a", |ui| {
            for (key, name) in FOLDERS {
                if key != "star" && ui.button(name).clicked() {
                    *cmd = Command::Update(json!({"folder":key}));
                    ui.close_menu();
                }
            }
            for folder in arr(&data["folders"]) {
                let local = s(&folder["local"]);
                if local.starts_with("custom:") && ui.button(folder_name(local)).clicked() {
                    *cmd = Command::Update(json!({"folder":local}));
                    ui.close_menu();
                }
            }
        });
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
        let trash=self.opened.map(|mid|arr(&data["messages"]).iter().any(|m|id(m)==mid && m["folder"]=="trash")).unwrap_or(FOLDERS[self.folder].0=="trash" && self.custom_folder.is_empty());
        if trash {
            ui.menu_button("Eliminar para siempre", |ui| {
                if ui.button("Confirmar eliminación").clicked() {
                    *cmd = Command::Update(json!({"permanent_delete":true}));
                    ui.close_menu();
                }
            });
        } else if self.opened.is_none() && ui.button("Papelera").on_hover_text("Supr").clicked() {
            *cmd = Command::Update(json!({"folder":"trash"}))
        }
    }
    fn read(
        &mut self,
        db: &Connection,
        ui: &mut Ui,
        data: &Value,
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
                .on_hover_text("S")
                .clicked()
            {
                *cmd = Command::Update(json!({"ids":[id(m)],"starred":m["starred"]!=true}))
            }
            ui.separator();
            if m["folder"]=="trash" || m["folder"]=="spam" {
                if ui.button("A Recibidos").clicked(){*cmd=Command::Update(json!({"folder":"inbox"}));}
            } else if ui.button("Archivar").on_hover_text("E").clicked(){
                *cmd=Command::Update(json!({"folder":"archive"}));
            }
            if m["folder"]!="trash" && ui.button("Papelera").on_hover_text("Supr").clicked(){
                *cmd=Command::Update(json!({"folder":"trash"}));
            }
            ui.menu_button(Text::new("•••").strong(),|ui|{
                ui.set_min_width(188.);
                self.toolbar(ui,data,labels,m["unread"]==true,cmd);
                ui.separator();
                    let sender_email = email_of(s(&m["sender"]));
                    let trusted = arr(&data["trusted"]).iter().any(|value| {
                        s(&value["sender"]) == sender_email
                            && s(&value["owner"]) == s(&m["owner"])
                            && value["load_images"] == true
                    });
                    if trusted {
                        ui.label(
                            Text::new("Remitente de confianza")
                                .small()
                                .color(look::muted()),
                        );
                        if ui.button("Quitar confianza").clicked() {
                            *cmd = Command::Api(
                                "/api/trusted".into(),
                                json!({"owner":s(&m["owner"]),"sender":sender_email,"delete":true}),
                            );
                        }
                    } else if ui.button("Confiar en este remitente").clicked() {
                        *cmd = Command::Api(
                            "/api/trusted".into(),
                            json!({"owner":s(&m["owner"]),"sender":sender_email,"load_images":true}),
                        );
                    }
                if ui.button("Exportar EML").clicked(){*cmd=Command::Export(id(m));}
                if !matches!(*cmd,Command::None){ui.close_menu();}
            }).response.on_hover_text("Más acciones");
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
                if !s(&m["cc"]).is_empty() {
                    ui.label(Text::new(format!("CC {}", s(&m["cc"]))).color(look::muted()));
                }
                if !s(&m["reply_to"]).is_empty() {
                    ui.label(
                        Text::new(format!("Responder a {}", s(&m["reply_to"])))
                            .color(look::muted()),
                    );
                }
                if data["me"] == "*" {
                    ui.label(
                        Text::new(format!("Cuenta {}", s(&m["owner"])))
                            .small()
                            .color(look::muted()),
                    );
                }
                let warnings = arr(&m["warnings"]);
                if !warnings.is_empty() {
                    ui.add_space(8.);
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.strong("Revisa este correo");
                        for warning in warnings {
                            ui.label(format!("• {}", s(warning)));
                        }
                        ui.label(
                            Text::new(
                                "Brisa no ejecuta adjuntos ni abre enlaces sin tu confirmación.",
                            )
                            .small()
                            .color(look::muted()),
                        );
                    });
                }
                if !s(&m["authentication"]).is_empty() {
                    ui.label(
                        Text::new(format!(
                            "Autenticación del servidor: {}",
                            s(&m["authentication"])
                        ))
                        .small()
                        .color(look::muted()),
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    if !s(&m["list_unsubscribe"]).is_empty() {
                        ui.label(
                            Text::new(format!(
                                "Baja de la lista: {}",
                                s(&m["list_unsubscribe"])
                            ))
                            .small()
                            .color(look::muted()),
                        );
                    }
                });
                ui.add_space(10.);
                let owner = if s(&m["owner"]).is_empty() {
                    me
                } else {
                    s(&m["owner"])
                };
                if let Some(Some(html)) = &self.mime {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.plain, false, "Con formato");
                        ui.selectable_value(&mut self.plain, true, "Texto plano");
                    });
                    ui.add_space(10.);
                    if !self.plain {
                        let trusted = arr(&data["trusted"]).iter().any(|value| {
                            s(&value["sender"]) == email_of(s(&m["sender"]))
                                && s(&value["owner"]) == s(&m["owner"])
                                && value["load_images"] == true
                        });
                        crate::mailview::show_with_images(ui, html, trusted || crate::general::get(db,"external_images").as_deref()!=Some("0"));
                    }
                } else if self.mime.is_none()
                    && crate::imap::enabled(owner)
                    && !matches!(s(&m["folder"]), "sent" | "draft" | "scheduled")
                    && m["label"] != "Importado"
                {
                    if self.recovery.is_some() {
                        ui.label("Buscando el original en el servidor…");
                    } else if self.attempted_html != Some(id(m)) || ui
                        .button("Recuperar formato original")
                        .on_hover_text(
                            "Busca en el servidor el HTML de este mensaje antiguo.",
                        )
                        .clicked()
                    {
                        if let Some(path) = db.path() {
                            let path = path.to_owned();
                            let owner = owner.to_owned();
                            let mid = id(m);
                            let ctx = ui.ctx().clone();
                            let (tx, rx) = std::sync::mpsc::channel();
                            self.attempted_html=Some(mid);
                            self.recovery = Some((mid, rx));
                            std::thread::spawn(move || {
                                let _ = tx.send(crate::imap::recover(&path, &owner, mid).ok());
                                ctx.request_repaint();
                            });
                        }
                    }
                }
                if self.plain || self.mime.as_ref().and_then(Option::as_ref).is_none() {
                    ui.add(
                        egui::Label::new(Text::new(s(&m["body"])).size(16.))
                            .wrap()
                            .selectable(true),
                    );
                }
                ui.add_space(15.);
                let files=arr(&m["attachments"]);
                if !files.is_empty() {
                    ui.separator();
                    ui.add_space(6.);
                    ui.strong(format!("Archivos adjuntos ({})",files.len()));
                }
                for f in files {
                    let name=s(&f["name"]);
                    let ext=Path::new(name).extension().and_then(|v|v.to_str())
                        .filter(|v|!v.is_empty() && v.len()<=6 && v.chars().all(|c|c.is_ascii_alphanumeric()))
                        .unwrap_or("ARCH").to_ascii_uppercase();
                    let bytes=f["size"].as_u64().unwrap_or_default();
                    let size=if bytes>=1048576 {format!("{:.1} MB",bytes as f64/1048576.)}else{format!("{} KB",bytes.div_ceil(1024))};
                    egui::Frame::new().fill(look::soft()).stroke(egui::Stroke::new(1.,look::accent())).corner_radius(12).inner_margin(12).show(ui,|ui|{
                        ui.set_width(ui.available_width().min(660.));
                        let wide=ui.available_width()>460.;
                        ui.horizontal(|ui|{
                            egui::Frame::new().fill(BLUE).corner_radius(7).inner_margin(8).show(ui,|ui|{
                                ui.label(Text::new(ext).strong().color(Color::WHITE));
                            });

                            ui.vertical(|ui|{
                                ui.set_width((ui.available_width()-if wide{215.}else{0.}).max(60.));
                                ui.add(egui::Label::new(Text::new(name).strong().color(look::ink())).truncate()).on_hover_text(name);
                                ui.small(size);
                            });
                            if wide {attachment_actions(ui,f,cmd);}
                        });
                        if !wide {ui.horizontal_wrapped(|ui|attachment_actions(ui,f,cmd));}
                    });
                    ui.add_space(4.);
                }
                ui.add_space(15.);
                ui.horizontal_wrapped(|ui| {
                    if action(ui, "Responder", 116.) {
                        self.draft = Some(Draft::reply(m, owner, 0))
                    }
                    if ui.button("Responder a todos").clicked() {
                        self.draft = Some(Draft::reply(m, owner, 1))
                    }
                    if ui.button("Reenviar").clicked() {
                        self.draft = Some(Draft::reply(m, owner, 2))
                    }
                });
            });
    }
    fn list(&mut self, ui: &mut Ui, data: &Value, labels: &BTreeSet<&str>, cmd: &mut Command) {
        let title = if self.filter.everywhere {
            "Todos los correos".to_string()
        } else if !self.custom_folder.is_empty() {
            folder_name(&self.custom_folder).to_string()
        } else if self.label.is_empty() {
            FOLDERS[self.folder].1.to_string()
        } else {
            self.label.clone()
        };
        ui.horizontal_wrapped(|ui| {
            ui.heading(&title);
            let folder=FOLDERS[self.folder].0;
            if matches!(folder,"spam"|"trash") && self.custom_folder.is_empty() && self.label.is_empty() && !self.filter.everywhere {
                let caption=if folder=="spam" {"Vaciar spam"}else{"Vaciar papelera"};
                let ids:Vec<i64>=arr(&data["messages"]).iter().filter(|m|m["folder"]==folder).map(id).collect();
                if ui.add_enabled(!ids.is_empty(),Button::new(caption)).clicked(){
                    let mut counts=std::collections::BTreeMap::new();
                    for m in arr(&data["messages"]).iter().filter(|m|m["folder"]==folder) {
                        *counts.entry(s(&m["owner"])).or_insert(0usize)+=1;
                    }
                    self.empty_request=Some(json!({"empty_folder":folder,"owner":data["me"],"ids":ids,"counts":counts}));
                }
            }
            ui.add_space(12.);
            if ui.selectable_label(!self.unread, "Todos").clicked() {
                self.unread = false;
            }
            if ui.selectable_label(self.unread, "Sin leer").clicked() {
                self.unread = true;
            }
            if ui.selectable_label(self.filter.attachments, "Con adjuntos").clicked() {
                self.filter.attachments = !self.filter.attachments;
            }
            let count = self.filter.active() - self.filter.attachments as usize;
            let filters = if count == 0 { "Filtros".to_owned() } else { format!("Filtros ({count})") };
            if ui.selectable_label(self.filters_open || count > 0, filters)
                .on_hover_text("Ámbito, campo, fechas, orden y destacados")
                .clicked()
            {
                self.filters_open = !self.filters_open;
            }
            if (self.filter.active() > 0 || self.unread)
                && ui.small_button("Limpiar filtros").on_hover_text("Conservar el texto de búsqueda").clicked()
            {
                self.filter = MailFilter::default();
                self.unread = false;
            }
            ui.add_space(6.);
            if crate::look::action(ui,"Actualizar todo").on_hover_text("Todas las cuentas conectadas y sus carpetas · Ctrl+R").clicked() {
                *cmd = Command::Sync
            }
            if !self.query.is_empty() && ui.button("Guardar búsqueda").clicked() {
                self.settings_open = true;
                self.forms.search_query = self.query.clone();
                if self.forms.search_name.is_empty() {
                    self.forms.search_name = self.query.chars().take(40).collect();
                }
            }
            if data["settings"]["threads"] == true {
                ui.label(Text::new("Hilos agrupados").small().color(look::muted()));
            }
        });
        // Barra de filtros del buscador. La selección se conserva al filtrar.
        if self.filters_open {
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
                if ui.selectable_label(self.filter.starred, "★ Destacados").clicked() {
                    self.filter.starred = !self.filter.starred;
                }
            });
        }
        let query = parse_query(&self.query);
        let today = chrono::Local::now().date_naive();
        let mut rows: Vec<_> = arr(&data["messages"])
            .iter()
            .filter(|m| {
                message_matches(
                    m,
                    self.folder,
                    &self.label,
                    &self.custom_folder,
                    self.unread,
                    &query,
                    &self.filter,
                    today,
                )
            })
            .collect();
        sort_messages(&mut rows, self.filter.sort);
        self.visible_ids = rows.iter().map(|m| id(m)).collect();
        if self
            .cursor_id
            .is_none_or(|cursor| !self.visible_ids.contains(&cursor))
        {
            self.cursor_id = self.visible_ids.first().copied();
        }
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
                    ui.menu_button("Ayuda de búsqueda", |ui| {
                        ui.label("Puedes combinar varios términos");
                        ui.monospace("de:ana asunto:viaje");
                        ui.monospace("etiqueta:trabajo con:adjunto");
                        ui.monospace("sin:leer es:destacado");
                        ui.monospace("despues:2026-01-01 antes:2026-02-01");
                    });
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
                if ui.small_button("Deseleccionar todo").clicked() {
                    self.checked.clear();
                    return;
                }
                let mark = rows
                    .iter()
                    .any(|m| self.checked.contains(&id(m)) && m["unread"] == true);
                self.toolbar(ui, data, labels, mark, cmd);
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
                    if self.filter.active() > 0 || self.unread {
                        clear = ui.button("Limpiar filtros").clicked();
                    }
                    if !self.query.is_empty() && !self.filter.everywhere
                        && ui.button("Buscar en todas las carpetas").clicked()
                    {
                        self.filter.everywhere = true;
                    }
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
        // Agrupación por hilos: representante + contador, expandible.
        let threads_on = data["settings"]["threads"] == true && self.query.is_empty();
        let mut display: Vec<(&Value, usize, String, bool)> = Vec::new();
        if threads_on {
            let mut counts: std::collections::HashMap<String, usize> = Default::default();
            for m in &rows {
                *counts.entry(s(&m["thread_key"]).to_owned()).or_default() += 1;
            }
            let mut seen = HashSet::new();
            for m in &rows {
                let key = s(&m["thread_key"]).to_owned();
                let count = counts.get(&key).copied().unwrap_or(1);
                if count <= 1 {
                    display.push((m, 1, key, false));
                } else if self.expanded_threads.contains(&key) {
                    display.push((m, count, key, true));
                } else if seen.insert(key.clone()) {
                    display.push((m, count, key, false));
                }
            }
        } else {
            display = rows
                .iter()
                .map(|m| (*m, 1, s(&m["thread_key"]).to_owned(), false))
                .collect();
        }
        ScrollArea::vertical()
            .id_salt((
                (
                    "lista_correo",
                    self.folder,
                    &self.label,
                    &self.custom_folder,
                    self.unread,
                    &self.query,
                ),
                (
                    self.filter.everywhere,
                    self.filter.field,
                    self.filter.starred,
                    self.filter.attachments,
                    self.filter.period,
                    self.filter.sort,
                    threads_on,
                ),
            ))
            .show_rows(ui, 62., display.len(), |ui, range| {
                for i in range {
                    let (m, thread_count, thread_key, expanded) = &display[i];
                    let m = *m;
                    let key = id(m);
                    ui.horizontal(|ui| {
                        if *thread_count > 1 {
                            let label = if *expanded {
                                format!("▾ {thread_count}")
                            } else {
                                format!("▸ {thread_count}")
                            };
                            if ui
                                .add_sized([46., 62.], Button::new(label))
                                .on_hover_text("Mostrar u ocultar el hilo")
                                .clicked()
                            {
                                if !self.expanded_threads.remove(thread_key) {
                                    self.expanded_threads.insert(thread_key.clone());
                                }
                            }
                        }
                        let folder_tag = if self.filter.everywhere {
                            Some(folder_name(s(&m["folder"])).to_owned())
                        } else if data["me"] == "*" {
                            Some(s(&m["owner"]).to_owned())
                        } else if m["answered"] == true {
                            Some("Respondido".to_owned())
                        } else if !s(&m["scheduled_at"]).is_empty() {
                            Some(format!("Programado {}", stamp(&m["scheduled_at"], false)))
                        } else if !s(&m["snoozed_until"]).is_empty() {
                            Some(format!("Hasta {}", stamp(&m["snoozed_until"], false)))
                        } else {
                            None
                        };
                        match row(
                            ui,
                            m,
                            s(&data["me"]),
                            self.checked.contains(&key),
                            self.cursor_id == Some(key),
                            folder_tag.as_deref(),
                        ) {
                            Some(0) => {
                                if !self.checked.remove(&key) {
                                    self.checked.insert(key);
                                }
                                self.cursor_id = Some(key);
                            }
                            Some(1) => {
                                *cmd = Command::Update(
                                    json!({"ids":[key],"starred":m["starred"]!=true}),
                                )
                            }
                            Some(3) => {
                                *cmd = Command::Update(json!({"ids":[key],"unread":m["unread"]!=true}));
                            }
                            Some(_) => {
                                self.cursor_id = Some(key);
                                if matches!(s(&m["folder"]), "draft" | "scheduled") {
                                    self.draft = Some(Draft::edit(m))
                                } else {
                                    *cmd = Command::Open(key)
                                }
                            }
                            None => {}
                        }
                    });
                }
            });
    }
    fn settings_window(&mut self, ui: &mut Ui, data: &Value, cmd: &mut Command) {
        if !self.settings_open {
            return;
        }
        let owner = if data["me"] == "*" {
            arr(&data["accounts"])
                .first()
                .map(|value| s(value).to_owned())
                .unwrap_or_default()
        } else {
            s(&data["me"]).to_owned()
        };
        if !self.forms.loaded {
            self.forms.display_name = s(&data["settings"]["display_name"]).into();
            self.forms.signature = s(&data["settings"]["signature"]).into();
            self.forms.reply_to = s(&data["settings"]["reply_to"]).into();
            if self.forms.rule_field.is_empty() {
                self.forms.rule_field = "from".into();
                self.forms.rule_operator = "contains".into();
                self.forms.rule_action = "label".into();
            }
            self.forms.loaded = true;
        }
        let mut open = true;
        egui::Window::new("Ajustes de correo")
            .open(&mut open)
            .default_width(680.)
            .default_height(620.)
            .show(ui.ctx(), |ui| {
                ui.label(
                    Text::new(format!("Cuenta: {owner}"))
                        .small()
                        .color(look::muted()),
                );
                ScrollArea::vertical()
                    .id_salt("ajustes_correo")
                    .show(ui, |ui| {
                        ui.heading("Cuenta y avisos");
                        let settings = &data["settings"];
                        let mut notifications = settings["notifications"] == true;
                        let mut tray = settings["tray"] == true;
                        let mut close_to_tray = settings["close_to_tray"] == true;
                        let mut threads = settings["threads"] == true;
                        let mut unified = settings["unified"] == true;
                        let mut undo = settings["undo_seconds"].as_i64().unwrap_or(10);
                        let mut changed = false;
                        changed |= ui
                            .checkbox(&mut notifications, "Notificaciones del sistema")
                            .changed();
                        changed |= ui
                            .checkbox(&mut tray, "Icono en la bandeja del sistema")
                            .changed();
                        changed |= ui
                            .checkbox(&mut close_to_tray, "Cerrar a la bandeja")
                            .changed();
                        changed |= ui
                            .checkbox(&mut threads, "Agrupar por hilos")
                            .changed();
                        changed |= ui
                            .checkbox(&mut unified, "Bandeja unificada por defecto")
                            .changed();
                        ui.horizontal(|ui| {
                            ui.label("Deshacer envío (segundos)");
                            changed |= ui
                                .add(egui::DragValue::new(&mut undo).range(0..=120))
                                .changed();
                        });
                        if changed {
                            *cmd = Command::Api(
                                "/api/mail-settings".into(),
                                json!({"owner":owner,"notifications":notifications,"tray":tray,
                                       "close_to_tray":close_to_tray,"threads":threads,
                                       "unified":unified,"undo_seconds":undo}),
                            );
                        }
                        ui.horizontal(|ui| {
                            ui.label("Nombre visible");
                            ui.add(
                                TextEdit::singleline(&mut self.forms.display_name)
                                    .desired_width(260.),
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label("Responder a");
                            ui.add(
                                TextEdit::singleline(&mut self.forms.reply_to)
                                    .desired_width(260.),
                            );
                        });
                        ui.label("Firma");
                        ui.add(
                            TextEdit::multiline(&mut self.forms.signature)
                                .desired_width(f32::INFINITY)
                                .desired_rows(3),
                        );
                        if ui.button("Guardar identidad y firma").clicked() {
                            *cmd = Command::Api(
                                "/api/mail-settings".into(),
                                json!({"owner":owner,"display_name":self.forms.display_name,
                                       "reply_to":self.forms.reply_to,
                                       "signature":self.forms.signature}),
                            );
                        }
                        ui.menu_button("Olvidar credenciales guardadas", |ui| {
                            ui.label("Se borrarán del llavero del sistema.");
                            if ui.button("Confirmar olvido").clicked() {
                                *cmd = Command::Api(
                                    "/api/mail-settings".into(),
                                    json!({"owner":owner,"forget_credentials":true}),
                                );
                                ui.close_menu();
                            }
                        });

                        ui.separator();
                        ui.heading("Reglas");
                        for rule in arr(&data["rules"]) {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(format!(
                                    "{} · {} {} «{}» → {} {}",
                                    s(&rule["name"]),
                                    s(&rule["field"]),
                                    s(&rule["operator"]),
                                    s(&rule["pattern"]),
                                    s(&rule["action"]),
                                    s(&rule["action_value"])
                                ));
                                let mut enabled = rule["enabled"] == true;
                                if ui.checkbox(&mut enabled, "Activa").changed() {
                                    let mut payload = rule.clone();
                                    payload["owner"] = json!(owner);
                                    payload["enabled"] = json!(enabled);
                                    *cmd = Command::Api("/api/rules".into(), payload);
                                }
                                if ui.small_button("Borrar").clicked() {
                                    *cmd = Command::Api(
                                        "/api/rules".into(),
                                        json!({"owner":owner,"id":rule["id"],"delete":true}),
                                    );
                                }
                            });
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.forms.rule_name)
                                    .hint_text("Nombre")
                                    .desired_width(130.),
                            );
                            egui::ComboBox::from_id_salt("regla_campo")
                                .selected_text(&self.forms.rule_field)
                                .show_ui(ui, |ui| {
                                    for field in
                                        ["from", "to", "cc", "subject", "body", "label", "attachment"]
                                    {
                                        ui.selectable_value(
                                            &mut self.forms.rule_field,
                                            field.to_owned(),
                                            field,
                                        );
                                    }
                                });
                            egui::ComboBox::from_id_salt("regla_operador")
                                .selected_text(&self.forms.rule_operator)
                                .show_ui(ui, |ui| {
                                    for operator in [
                                        "contains",
                                        "equals",
                                        "starts",
                                        "ends",
                                        "not_contains",
                                        "regex",
                                    ] {
                                        ui.selectable_value(
                                            &mut self.forms.rule_operator,
                                            operator.to_owned(),
                                            operator,
                                        );
                                    }
                                });
                            ui.add(
                                TextEdit::singleline(&mut self.forms.rule_pattern)
                                    .hint_text("Texto o regex")
                                    .desired_width(150.),
                            );
                            egui::ComboBox::from_id_salt("regla_accion")
                                .selected_text(&self.forms.rule_action)
                                .show_ui(ui, |ui| {
                                    for action in [
                                        "label",
                                        "star",
                                        "read",
                                        "archive",
                                        "trash",
                                        "spam",
                                        "inbox",
                                        "move",
                                        "snooze",
                                        "mute",
                                    ] {
                                        ui.selectable_value(
                                            &mut self.forms.rule_action,
                                            action.to_owned(),
                                            action,
                                        );
                                    }
                                });
                            ui.add(
                                TextEdit::singleline(&mut self.forms.rule_value)
                                    .hint_text("Valor")
                                    .desired_width(120.),
                            );
                        });
                        ui.horizontal(|ui| {
                            if ui.button("Crear regla").clicked() {
                                *cmd = Command::Api(
                                    "/api/rules".into(),
                                    json!({"owner":owner,"name":self.forms.rule_name,
                                           "field":self.forms.rule_field,
                                           "operator":self.forms.rule_operator,
                                           "pattern":self.forms.rule_pattern,
                                           "action":self.forms.rule_action,
                                           "action_value":self.forms.rule_value,
                                           "enabled":true,"priority":100}),
                                );
                            }
                            if ui.button("Crear y aplicar a Recibidos").clicked() {
                                *cmd = Command::Api(
                                    "/api/rules".into(),
                                    json!({"owner":owner,"name":self.forms.rule_name,
                                           "field":self.forms.rule_field,
                                           "operator":self.forms.rule_operator,
                                           "pattern":self.forms.rule_pattern,
                                           "action":self.forms.rule_action,
                                           "action_value":self.forms.rule_value,
                                           "enabled":true,"priority":100,
                                           "apply_existing":true}),
                                );
                            }
                        });

                        ui.separator();
                        ui.heading("Plantillas");
                        for template in arr(&data["templates"]) {
                            ui.horizontal(|ui| {
                                ui.label(s(&template["name"]));
                                if ui.small_button("Editar").clicked() {
                                    self.forms.template_name = s(&template["name"]).into();
                                    self.forms.template_subject =
                                        s(&template["subject"]).into();
                                    self.forms.template_body = s(&template["body"]).into();
                                }
                                if ui.small_button("Borrar").clicked() {
                                    *cmd = Command::Api(
                                        "/api/templates".into(),
                                        json!({"owner":owner,"id":template["id"],"delete":true}),
                                    );
                                }
                            });
                        }
                        ui.add(
                            TextEdit::singleline(&mut self.forms.template_name)
                                .hint_text("Nombre de plantilla"),
                        );
                        ui.add(
                            TextEdit::singleline(&mut self.forms.template_subject)
                                .hint_text("Asunto"),
                        );
                        ui.add(
                            TextEdit::multiline(&mut self.forms.template_body)
                                .hint_text("Texto")
                                .desired_rows(3),
                        );
                        if ui.button("Guardar plantilla").clicked() {
                            *cmd = Command::Api(
                                "/api/templates".into(),
                                json!({"owner":owner,"name":self.forms.template_name,
                                       "subject":self.forms.template_subject,
                                       "body":self.forms.template_body}),
                            );
                        }

                        ui.separator();
                        ui.heading("Contactos");
                        for contact in arr(&data["contacts"]).iter().take(30) {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(format!(
                                    "{}{} <{}> · {} usos",
                                    if contact["favorite"] == true { "★ " } else { "" },
                                    s(&contact["name"]),
                                    s(&contact["email"]),
                                    contact["uses"]
                                ));
                                if ui.small_button("Favorito").clicked() {
                                    *cmd = Command::Api(
                                        "/api/contacts".into(),
                                        json!({"owner":owner,"email":contact["email"],
                                               "name":contact["name"],
                                               "favorite":contact["favorite"]!=true}),
                                    );
                                }
                                if ui.small_button("Borrar").clicked() {
                                    *cmd = Command::Api(
                                        "/api/contacts".into(),
                                        json!({"owner":owner,"email":contact["email"],
                                               "name":"","delete":true}),
                                    );
                                }
                            });
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.forms.contact_name)
                                    .hint_text("Nombre"),
                            );
                            ui.add(
                                TextEdit::singleline(&mut self.forms.contact_email)
                                    .hint_text("correo@ejemplo.es"),
                            );
                            if ui.button("Añadir contacto").clicked() {
                                *cmd = Command::Api(
                                    "/api/contacts".into(),
                                    json!({"owner":owner,"name":self.forms.contact_name,
                                           "email":self.forms.contact_email,"favorite":false}),
                                );
                            }
                        });

                        ui.separator();
                        ui.heading("Remitentes de confianza");
                        ui.label(
                            Text::new("Sus imágenes externas se cargan automáticamente.")
                                .small()
                                .color(look::muted()),
                        );
                        for trusted in arr(&data["trusted"]) {
                            ui.horizontal(|ui| {
                                ui.label(s(&trusted["sender"]));
                                if ui.small_button("Quitar").clicked() {
                                    *cmd = Command::Api(
                                        "/api/trusted".into(),
                                        json!({"owner":owner,"sender":trusted["sender"],
                                               "delete":true}),
                                    );
                                }
                            });
                        }
                        ui.horizontal(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.forms.trusted_sender)
                                    .hint_text("remitente@ejemplo.es"),
                            );
                            if ui.button("Confiar").clicked() {
                                *cmd = Command::Api(
                                    "/api/trusted".into(),
                                    json!({"owner":owner,"sender":self.forms.trusted_sender,
                                           "load_images":true}),
                                );
                            }
                        });

                        ui.separator();
                        ui.heading("Carpetas del servidor");
                        for folder in arr(&data["folders"]) {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(format!(
                                    "{} → {}",
                                    s(&folder["remote"]),
                                    folder_name(s(&folder["local"]))
                                ));
                                if s(&folder["local"]).starts_with("custom:") {
                                    if ui.small_button("Borrar").clicked() {
                                        *cmd = Command::Api(
                                            "/api/folders".into(),
                                            json!({"owner":owner,"action":"delete",
                                                   "remote":folder["remote"]}),
                                        );
                                    }
                                }
                            });
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.forms.folder_name)
                                    .hint_text("Nueva carpeta o nuevo nombre"),
                            );
                            if ui.button("Crear carpeta").clicked() {
                                *cmd = Command::Api(
                                    "/api/folders".into(),
                                    json!({"owner":owner,"action":"create",
                                           "remote":self.forms.folder_name}),
                                );
                            }
                            if !self.custom_folder.is_empty()
                                && ui.button("Renombrar carpeta abierta").clicked()
                            {
                                let remote = self
                                    .custom_folder
                                    .strip_prefix("custom:")
                                    .unwrap_or_default()
                                    .to_owned();
                                *cmd = Command::Api(
                                    "/api/folders".into(),
                                    json!({"owner":owner,"action":"rename","remote":remote,
                                           "new_remote":self.forms.folder_name}),
                                );
                            }
                        });

                        ui.separator();
                        ui.heading("Búsquedas guardadas");
                        for search in arr(&data["saved_searches"]) {
                            ui.horizontal(|ui| {
                                ui.label(format!(
                                    "{}: {}",
                                    s(&search["name"]),
                                    s(&search["query"])
                                ));
                                if ui.small_button("Borrar").clicked() {
                                    *cmd = Command::Api(
                                        "/api/saved-searches".into(),
                                        json!({"owner":owner,"id":search["id"],"delete":true}),
                                    );
                                }
                            });
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut self.forms.search_name)
                                    .hint_text("Nombre"),
                            );
                            ui.add(
                                TextEdit::singleline(&mut self.forms.search_query)
                                    .hint_text("Consulta"),
                            );
                            if ui.button("Guardar búsqueda").clicked() {
                                *cmd = Command::Api(
                                    "/api/saved-searches".into(),
                                    json!({"owner":owner,"name":self.forms.search_name,
                                           "query":self.forms.search_query}),
                                );
                            }
                        });
                        ui.separator();
                        ui.label(
                            Text::new(
                                "Atajos: C redactar · Ctrl+K buscar · Ctrl+R actualizar · J/K navegar · Enter abrir · E archivar · U leído/no leído · S destacar · R responder · A responder a todos · F reenviar · Supr papelera.",
                            )
                            .small()
                            .color(look::muted()),
                        );
                    });
            });
        self.settings_open = open;
    }

    fn preview_window(&mut self, ui: &mut Ui) {
        let Some(preview) = self.preview.clone() else {
            return;
        };
        let mut open = true;
        egui::Window::new("Vista previa segura del adjunto")
            .open(&mut open)
            .default_width(620.)
            .show(ui.ctx(), |ui| {
                ui.strong(s(&preview["name"]));
                ui.label(format!(
                    "{} · {} bytes",
                    s(&preview["mime"]),
                    preview["size"]
                ));
                ui.label(
                    Text::new(format!("SHA-256 {}", s(&preview["sha256"])))
                        .small()
                        .color(look::muted()),
                );
                if preview["kind"] == "binary" {
                    ui.label(
                        Text::new(
                            "Sin vista previa ejecutable: solo metadatos y huella SHA-256.",
                        )
                        .color(look::text(Color::from_rgb(195, 64, 48))),
                    );
                }
                if let Some(data) = preview["data"].as_str() {
                    let html = format!(
                        "<img src=\"data:{};base64,{}\">",
                        s(&preview["mime"]),
                        data
                    );
                    crate::mailview::show(ui, &html);
                }
                let entries = arr(&preview["entries"]);
                if !entries.is_empty() {
                    ui.strong("Contenido del ZIP");
                    ScrollArea::vertical()
                        .id_salt("zip_previa")
                        .max_height(220.)
                        .show(ui, |ui| {
                            for entry in entries {
                                ui.label(format!(
                                    "{} · {} bytes",
                                    s(&entry["name"]),
                                    entry["size"]
                                ));
                            }
                        });
                }
                if !s(&preview["text"]).is_empty() {
                    ScrollArea::vertical()
                        .id_salt("texto_previa")
                        .max_height(360.)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(s(&preview["text"]))
                                    .wrap()
                                    .selectable(true),
                            );
                        });
                }
            });
        if !open {
            self.preview = None;
        }
    }

    pub fn show(&mut self, ui: &mut Ui, db: &Connection, search: &str, notice: &mut String) {
        if self.data.is_none() {
            match crate::api(db, "/api/mail", None) {
                Ok(data) => {
                    self.data=Some(Arc::new(data));
                    if let Some(mid)=self.opened {
                        if self.mime.as_ref().and_then(Option::as_ref).is_none(){
                            self.mime=crate::mail::read_mime(db,&self.owner_of(mid),mid).unwrap_or_default();
                        }
                    }
                },
                Err(e) => {
                    ui.label(format!("No se pudo abrir el buzón: {e}"));
                    return;
                }
            }
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        self.unread_total = data["unread_total"].as_u64().unwrap_or_default() as usize;
        self.notifications_enabled = data["settings"]["notifications"] == true;
        self.tray_enabled = data["settings"]["tray"] == true;
        self.close_to_tray = data["settings"]["close_to_tray"] == true;
        self.settings_loaded = true;
        if !self.unified_applied {
            self.unified_applied = true;
            if data["settings"]["unified"] == true && data["me"] != "*" {
                self.pending_account_switch = true;
            }
        }
        if self.compose_request {
            self.compose_request = false;
            if self.draft.is_none() {
                self.draft = Some(Draft::new(&data));
            }
        }
        if let Some((_, deadline)) = self.undo_send {
            if Instant::now() >= deadline {
                self.undo_send = None;
                self.data = None;
                self.force_sync = Some(s(&data["me"]).to_owned());
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(250));
            }
        }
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
                        crate::mail::read_mime(db, &self.owner_of(*mid), *mid).unwrap_or_default();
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
        if self.pending_account_switch {
            self.pending_account_switch = false;
            cmd = Command::Account("*".into());
        }
        if let Some(draft) = &self.draft {
            let dirty_long_enough = draft
                .dirty_since
                .is_some_and(|since| since.elapsed() >= Duration::from_secs(3));
            let save_due = draft
                .last_saved
                .is_none_or(|saved| saved.elapsed() >= Duration::from_secs(10));
            if dirty_long_enough && save_due {
                cmd = Command::Submit(true);
            }
            if ui.input(|input| {
                input.modifiers.command && input.key_pressed(egui::Key::Enter)
            }) {
                cmd = Command::Submit(false);
            }
        } else {
            let typing = ui.ctx().memory(|memory| memory.focused().is_some());
            let (ctrl_k, ctrl_r) = ui.input(|input| {
                (
                    input.modifiers.command && input.key_pressed(egui::Key::K),
                    input.modifiers.command && input.key_pressed(egui::Key::R),
                )
            });
            if ctrl_k {
                self.focus_search_request = true;
            }
            if ctrl_r {
                cmd = Command::Sync;
            }
            if !typing && !self.settings_open && !ui.input(|i| i.modifiers.command || i.modifiers.alt) {
                let pressed = |key| ui.input(|input| input.key_pressed(key));
                let current_id = self.opened.or(self.cursor_id);
                let current = current_id.and_then(|wanted| {
                    arr(&data["messages"])
                        .iter()
                        .find(|message| id(message) == wanted)
                });
                if pressed(egui::Key::C) {
                    self.draft = Some(Draft::new(&data));
                } else if pressed(egui::Key::J) || pressed(egui::Key::K) {
                    if !self.visible_ids.is_empty() {
                        let position = self
                            .cursor_id
                            .and_then(|cursor| {
                                self.visible_ids.iter().position(|id| *id == cursor)
                            })
                            .unwrap_or_default();
                        let next = if pressed(egui::Key::J) {
                            (position + 1).min(self.visible_ids.len() - 1)
                        } else {
                            position.saturating_sub(1)
                        };
                        self.cursor_id = Some(self.visible_ids[next]);
                    }
                } else if pressed(egui::Key::Enter) {
                    if let Some(message) = current {
                        if matches!(s(&message["folder"]), "draft" | "scheduled") {
                            self.draft = Some(Draft::edit(message));
                        } else {
                            cmd = Command::Open(id(message));
                        }
                    }
                } else if pressed(egui::Key::E) {
                    if let Some(message) = current {
                        cmd = Command::Update(
                            json!({"ids":[id(message)],"folder":"archive"}),
                        );
                    }
                } else if pressed(egui::Key::U) {
                    if let Some(message) = current {
                        cmd = Command::Update(json!({
                            "ids":[id(message)],"unread":message["unread"]!=true
                        }));
                    }
                } else if pressed(egui::Key::S) {
                    if let Some(message) = current {
                        cmd = Command::Update(json!({
                            "ids":[id(message)],"starred":message["starred"]!=true
                        }));
                    }
                } else if pressed(egui::Key::Delete) {
                    if let Some(message) = current {
                        cmd = Command::Update(
                            json!({"ids":[id(message)],"folder":"trash"}),
                        );
                    }
                } else if pressed(egui::Key::R) {
                    if let Some(message) = current {
                        self.draft =
                            Some(Draft::reply(message, s(&message["owner"]), 0));
                    }
                } else if pressed(egui::Key::A) {
                    if let Some(message) = current {
                        self.draft =
                            Some(Draft::reply(message, s(&message["owner"]), 1));
                    }
                } else if pressed(egui::Key::F) {
                    if let Some(message) = current {
                        self.draft =
                            Some(Draft::reply(message, s(&message["owner"]), 2));
                    }
                }
            }
        }
        ui.visuals_mut().override_text_color = Some(look::ink());
        ui.spacing_mut().button_padding = egui::vec2(9., 6.);
        egui::SidePanel::left("carpetas")
            .exact_width(218.)
            .resizable(false)
            .show_separator_line(false)
            .frame(look::glass(false).inner_margin(12).outer_margin(egui::Margin{right:10,..Default::default()}))
            .show_inside(ui, |ui| {
                ui.add_enabled_ui(self.draft.is_none(), |ui| {
                    ScrollArea::vertical()
                        .id_salt("lateral_correo")
                        .show(ui, |ui| self.sidebar(ui, &data, &labels, &mut cmd));
                });
            });
        egui::CentralPanel::default()
            .frame(
                look::glass(true).inner_margin(18),
            )
            .show_inside(ui, |ui| {
                crate::transition(
                    ui,
                    (self.folder, self.draft.is_some(), self.opened, &self.label),
                );
                if let Some(draft) = &mut self.draft {
                    draft.prepare_editor(db);
                    let rendered = ScrollArea::vertical().id_salt("redaccion")
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| draft.render(ui, &data, notice)).inner;
                    if !matches!(rendered, Command::None) {
                        cmd = rendered;
                    }
                } else if let Some(m) = arr(&data["messages"])
                    .iter()
                    .find(|m| Some(id(m)) == self.opened)
                {
                    self.read(db, ui, &data, m, s(&data["me"]), &labels, &mut cmd);
                } else {
                    self.list(ui, &data, &labels, &mut cmd);
                }
            });
        self.settings_window(ui, &data, &mut cmd);
        self.preview_window(ui);
        if self.empty_request.as_ref().is_some_and(|req|req["owner"]!=data["me"] || req["empty_folder"]!=FOLDERS[self.folder].0 || self.opened.is_some()) {self.empty_request=None;}
        if let Some(req)=&self.empty_request {
            let spam=req["empty_folder"]=="spam";
            let mut active=true;
            let mut confirmed=false;
            let mut cancel=false;
            egui::Window::new(if spam{"Vaciar spam"}else{"Vaciar papelera"}).open(&mut active)
                .collapsible(false).resizable(false).default_width(420.).anchor(egui::Align2::CENTER_CENTER,egui::Vec2::ZERO)
                .show(ui.ctx(),|ui|{
                    ui.strong(format!("Mensajes sincronizados: {}",arr(&req["ids"]).len()));
                    if req["owner"]=="*" {ui.label("Todas las cuentas de la vista unificada");}
                    if let Some(counts)=req["counts"].as_object(){
                        for (owner,n) in counts {ui.label(format!("{owner} · {n}"));}
                    }
                    ui.label("Se incluyen los mensajes ocultos por los filtros.");
                    ui.label(if spam {"Se moverán a la papelera de cada cuenta."} else {"Se borrarán de este equipo y se solicitará su eliminación definitiva en el servidor. No se puede deshacer."});
                    ui.horizontal(|ui|{
                        cancel=ui.button("Cancelar").clicked();
                        confirmed=ui.button(if spam{"Mover a la papelera"}else{"Eliminar definitivamente"}).clicked();
                    });
                });
            if confirmed {cmd=Command::Empty(req.clone());}
            if confirmed || cancel || !active || req["owner"]!=data["me"] {self.empty_request=None;}
        }
        if let Some((message_id, deadline)) = self.undo_send {
            let seconds = deadline
                .saturating_duration_since(Instant::now())
                .as_secs()
                + 1;
            egui::Area::new(egui::Id::new("deshacer_envio"))
                .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0., -24.))
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(format!("Enviando en {seconds} s"));
                            if ui.button("Deshacer").clicked() {
                                cmd = Command::Update(json!({
                                    "ids":[message_id],"folder":"draft","scheduled_at":""
                                }));
                                self.undo_send = None;
                                *notice = "Envío deshecho; queda en Borradores".into();
                            }
                        });
                    });
                });
        }
        if !matches!(cmd, Command::None) {
            if let Err(e) = self.run(db, cmd, notice) {
                *notice = e.to_string();
            }
            ui.ctx().request_repaint();
        }
    }
}
fn belongs(m: &Value, folder: usize, label: &str) -> bool {
    belongs_custom(m, folder, label, "")
}

fn belongs_custom(m: &Value, folder: usize, label: &str, custom: &str) -> bool {
    if !custom.is_empty() {
        m["folder"] == custom
    } else if !label.is_empty() {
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
            16.,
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

fn message_preview(body: &str) -> String {
    // Limita el coste incluso si el mensaje empieza con miles de espacios.
    let mut preview = String::with_capacity(180);
    let mut space = false;
    for c in body.chars().take(1024) {
        if c.is_whitespace() {
            space = !preview.is_empty();
        } else if !c.is_control() {
            if space {
                preview.push(' ');
                space = false;
            }
            preview.push(c);
            if preview.len() >= 240 {
                break;
            }
        }
    }
    preview
}

#[test]
fn preview_collapses_layout_whitespace() {
    assert_eq!(message_preview("  Hola\r\n   Ana\t\t¡qué tal!  "), "Hola Ana ¡qué tal!");
    assert_eq!(message_preview("  \n "), "");
    assert!(message_preview(&"é".repeat(3000)).len() <= 243);
}

fn row(ui: &mut Ui, m: &Value, me: &str, checked: bool, selected: bool, folder_tag: Option<&str>) -> Option<u8> {
    use egui::{Align2, FontId, Rect, pos2, vec2};
    let (r, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 62.), egui::Sense::click());
    let p = ui.painter_at(r);
    let unread = m["unread"] == true;
    let x = r.left();
    let y = r.center().y;
    let bg = if checked || selected {
        look::soft()
    } else if response.hovered() {
        look::hover()
    } else if unread {
        look::choose(Color::from_rgb(243, 248, 255), Color::from_rgb(30, 44, 68))
    } else {
        look::panel()
    };
    p.rect_filled(r, 6., look::layer(bg, if checked || selected || response.hovered() {0.8} else if unread {0.36} else {0.09}));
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
    let outgoing = sender == me || matches!(s(&m["folder"]), "sent" | "draft" | "scheduled");
    let contact = if outgoing { s(&m["to"]) } else { sender };
    let label = contact_label(contact);
    let name = if outgoing && label.is_empty() {
        "Sin destinatario".to_owned()
    } else if outgoing {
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
        ][contact.bytes().map(usize::from).sum::<usize>() % 4];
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
        let preview = message_preview(s(&m["body"]));
        let files = arr(&m["attachments"]);
        let tag = folder_tag.unwrap_or_else(|| s(&m["label"]));
        let mut edge = right;
        if !files.is_empty() {
            let count = files.len();
            let caption = if count == 1 { "1 adjunto".to_owned() } else { format!("{count} adjuntos") };
            let badge = Rect::from_min_max(pos2(right - 88., y + 1.), pos2(right, y + 22.));
            p.rect_filled(badge, 10., look::soft());
            draw(badge.left() + 8., right - 4., y + 11., &caption, 12., look::accent());
            edge = badge.left() - 10.;
        }
        if !tag.is_empty() {
            let width = ((edge - split) * 0.34).clamp(72., 172.);
            draw(edge - width, edge, y + 11., tag, 12., look::text(tag_color(tag)));
            edge -= width + 10.;
        }
        draw(split, edge, y + 11., &preview, 13., look::muted());
    }
    let toggle = Rect::from_min_max(pos2(right - 78., y - 25.), pos2(right + 4., y + 1.));
    let res = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let offset = res.hover_pos().map_or(100., |pos| pos.x - x);
    let can_toggle = wide && !matches!(s(&m["folder"]), "draft" | "scheduled");
    let over_toggle = can_toggle && res.hover_pos().is_some_and(|pos| toggle.contains(pos));
    if can_toggle && res.hovered() {
        p.rect_filled(toggle, 10., if over_toggle { BLUE } else { look::soft() });
        p.text(
            toggle.center(), Align2::CENTER_CENTER,
            if unread { "Leído" } else { "Sin leer" },
            FontId::proportional(13.),
            if over_toggle { Color::WHITE } else { look::accent() },
        );
    } else {
        p.text(
            pos2(right, y - 11.),
            Align2::RIGHT_CENTER,
            stamp(&m["date"], false),
            FontId::proportional(13.),
            primary,
        );
    }
    if unread {
        p.rect_filled(Rect::from_center_size(pos2(x + 2., y), vec2(3., 25.)), 2., look::accent());
    }
    let code = if offset < 31. {
        0
    } else if offset < 60. {
        1
    } else if over_toggle {
        3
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
        3 if unread => "Marcar como leído",
        3 => "Marcar como no leído",
        _ => contact,
    });
    click.then_some(code)
}
impl Inbox {
    pub fn flush(&mut self, db: &Connection) -> Result<()> {
        if let Some(d) = self.draft.as_mut() {
            if d.to.is_empty()
                && d.cc.is_empty()
                && d.bcc.is_empty()
                && d.subject.is_empty()
                && d.body.trim().is_empty()
                && d.files.is_empty()
            {
                return Ok(());
            }
            let saved = crate::api(
                db,
                "/api/draft",
                Some(
                    d.payload(),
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
        if let Some(data) = inbox.data.as_mut().and_then(Arc::get_mut) {
            data["settings"]["undo_seconds"] = json!(0);
        }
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
            message_matches(&mail, 0, "", "", false, &parse_query(raw), filter, today)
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
            "",
            false,
            &parse_query(""),
            &everywhere,
            today
        ));
        assert!(message_matches(
            &trashed,
            8,
            "",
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

#[test]
fn formatted_mail_roundtrip() -> Result<()> {
    use crate::mail::{handle, init, read_mime};
    let db = Connection::open_in_memory()?;
    init(&db)?;
    let post = |path: &str, data: Value| handle(&db, path, Some(&data));
    post("/api/account", json!({"me":"ana"}))?;
    let html = "<p><strong>¡Hola!</strong> <em>José</em></p><p><br></p><p>• A &amp; B &lt;3</p>";
    let editor = crate::editor::Editor::new(html);
    let mut draft = Draft {
        owner: "ana@local".into(),
        to: "leo@local".into(),
        body: editor.text(),
        editor: Some(editor),
        ..Default::default()
    };
    draft.current = post("/api/draft", draft.payload())?["id"].as_i64();
    let data = handle(&db, "/api/mail", None)?;
    let mut reopened = Draft::edit(&data["messages"][0]);
    reopened.prepare_editor(&db);
    assert_eq!(reopened.payload()["visual_html"],html);
    assert_eq!(reopened.body, "¡Hola! José\n\n• A & B <3");
    post("/api/send", reopened.payload())?;
    post("/api/account", json!({"me":"leo"}))?;
    let received = handle(&db, "/api/mail", None)?;
    let msg = &received["messages"][0];
    assert_eq!(msg["body"], reopened.body);
    assert_eq!(read_mime(&db, "leo@local", id(msg))?.flatten().as_deref(),Some(html));
    Ok(())
}
