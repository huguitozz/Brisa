#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod account;
mod startup;
mod updater;
mod desktop;
mod docs;
mod canvas;
mod convert;
mod mailview;
mod editor;
mod fonts;
mod general;
mod imap;
mod inbox;
mod library;
mod look;
mod mail;
mod pdf;
mod provider;
mod setup;
mod spell;
mod sync;
mod word;

fn motion(ctx: &egui::Context, start: f64, duration: f64) -> f32 {
    let x = ((ctx.input(|i| i.time) - start) / duration).clamp(0., 1.) as f32;
    if x < 1. {
        ctx.request_repaint();
    }
    1. - (1. - x).powi(3)
}

pub fn transition(ui: &mut egui::Ui, key: impl std::hash::Hash) {
    let slot = ui
        .id()
        .with(("transition", std::any::type_name_of_val(&key)));
    let key = egui::Id::new(key);
    let now = ui.input(|i| i.time);
    let start = ui.data_mut(|d| {
        let state = d.get_temp_mut_or_insert_with(slot, || (key, now));
        if state.0 != key {
            *state = (key, now);
        }
        state.1
    });
    let p = motion(ui.ctx(), start, 0.24);
    ui.multiply_opacity(0.35 + 0.65 * p);
    if p < 1. {
        ui.add_space((1. - p) * 13.);
    }
}

use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Color32 as C, FontFamily, FontId, RichText};
use rusqlite::Connection;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const BLUE: C = C::from_rgb(36, 92, 229);
const INK: C = C::from_rgb(25, 37, 61);

fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(8))?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL;")?;
    let tx = db.unchecked_transaction()?;
    docs::init(&tx)?;
    mail::init(&tx)?;
    general::init(&tx)?;
    tx.commit()?;
    Ok(db)
}

// Despacho local entre módulos. No hay servidor ni sockets de escucha.
fn api(db: &Connection, path: &str, body: Option<Value>) -> Result<Value> {
    if path == "/api/docx" {
        return word::convert(body.as_ref().context("Falta el documento")?);
    }

    let run = |conn: &Connection| {
        if path.starts_with("/api/docs") || path.starts_with("/api/history/")
            || path.starts_with("/api/doc-templates")
            || path.starts_with("/api/personal-dict")
        {
            docs::handle(conn, path, body.as_ref())
        } else {
            mail::handle(conn, path, body.as_ref())
        }
    };
    if body.is_none() {
        return run(db);
    }
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    let result = run(&tx)?;
    tx.commit()?;
    Ok(result)
}

fn backup(db: &Connection, path: &Path, dest: &Path) -> Result<()> {
    ensure!(
        dest != path && (!dest.exists() || dest.canonicalize()? != path.canonicalize()?),
        "Selecciona un destino distinto de la base activa."
    );
    let dir = dest.parent().context("Selecciona una carpeta válida")?;
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    db.backup(rusqlite::DatabaseName::Main, tmp.path(), None)?;
    tmp.persist(dest)?;
    Ok(())
}

struct Brisa {
    db: Connection,
    path: PathBuf,
    setup: Option<setup::Setup>,
    has_account: bool,
    scheduler: sync::Scheduler,
    desktop: desktop::Desktop,
    quit_requested: bool,
    can_hide: bool,
    last_title: String,
    mail: inbox::Inbox,
    docs: library::Library,
    is_docs: bool,
    remove_email: Option<String>,
    settings_open: bool,
    search: String,
    notice: String,
    language: String,
    scale: f32,
    contrast: bool,
    backup_password: String,
    restore_password: String,
    log_open: bool,
    help_open: bool,
    updates: updater::Updates,
}

fn theme(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    crate::fonts::install(&mut fonts);
    ctx.set_fonts(fonts);
}
fn notify_event(event: Value) {
    let subject = event["subject"].as_str().unwrap_or("Sin asunto");
    let (title, body) = match event["kind"].as_str() {
        Some("snooze") => ("Correo pospuesto", subject.to_owned()),
        Some("reminder") => {
            ("Recordatorio de correo", format!("Sin respuesta: {subject}"))
        }
        _ => (
            "Correo nuevo",
            format!(
                "{} · {}",
                event["sender"].as_str().unwrap_or_default(),
                subject
            ),
        ),
    };
    desktop::notify(title, &body);
}
impl Brisa {
    // Antes de crear una superficie gráfica, conservar el mismo planificador,
    // contador y conexión D-Bus que usará la ventana al abrirse.
    #[cfg(target_os = "linux")]
    fn start_in_tray(&mut self) -> Result<bool> {
        use desktop::TrayAction;
        use std::time::{Duration, Instant};
        if !self.updates.take_tray_start() { return Ok(false); }
        let me: String = self.db.query_row("SELECT me FROM active_profile WHERE id=1", [], |r|r.get(0))?;
        let owner = if me=="*" {
            self.db.query_row("SELECT email FROM profiles ORDER BY email LIMIT 1",[],|r|r.get(0))?
        } else { me.clone() };
        if mail::setting(&self.db,&owner,"tray","1")!="1" {return Ok(false);}
        let ctx=egui::Context::default();
        let deadline=Instant::now()+Duration::from_secs(60);
        let mut registered=false;
        let mut recount=true;
        self.desktop.set_enabled(true);
        self.desktop.waiting_for_host(true);
        loop {
            let action=self.desktop.poll(&ctx);
            registered |= self.desktop.ready();
            match action {
                Some(TrayAction::Quit)=>{
                    if let Err(e)=self.updates.apply(false){
                        self.notice=format!("No se pudo instalar la actualización. {e}");
                        break;
                    }
                    if let Some(dir)=self.path.parent(){general::mark_session_clean(dir);}
                    return Ok(true);
                }
                Some(TrayAction::Open) if registered=>break,
                Some(TrayAction::Compose)=>{
                    self.mail.compose_request=true;
                    break;
                }
                Some(TrayAction::Refresh)=>self.scheduler.refresh("*"),
                _=>{}
            }
            if !self.desktop.ready() && (registered || Instant::now()>=deadline) {
                self.notice="Bandeja no disponible. Se ha abierto la ventana de Brisa.".into();
                break;
            }
            if let Some(dir)=self.path.parent(){ self.updates.tick(&ctx,dir,&mut self.notice); }
            if self.scheduler.tick(&ctx,&self.db,&self.path) || recount {
                recount=false;
                let unread=self.db.query_row(
                    "SELECT count(*) FROM messages WHERE folder='inbox' AND unread=1 AND (? OR owner=?)",
                    rusqlite::params![me=="*",me],|r|r.get::<_,usize>(0))?;
                self.desktop.set_unread(unread);
            }
            for event in std::mem::take(&mut self.scheduler.events) {
                if mail::setting(&self.db,&owner,"notifications","1")=="1" {notify_event(event);}
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        self.desktop.waiting_for_host(false);
        Ok(false)
    }

    fn flush(&mut self) -> Result<()> {
        self.docs.flush(&self.db)?;
        self.mail.flush(&self.db)
    }
    fn quit(&mut self, ctx: &egui::Context, install: bool) {
        match self.flush().and_then(|_| self.updates.apply(install)) {
            Ok(()) => {
                if let Some(dir) = self.path.parent() {
                    general::mark_session_clean(dir);
                }
                self.quit_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(error) => {
                self.notice = format!("No se pudo completar el cierre. {error}");
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
    }
    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            look::logo(ui, 42.);
            ui.label(
                RichText::new("Brisa")
                    .font(FontId::new(25., FontFamily::Name("Bold".into())))
                    .color(look::ink()),
            );
            ui.add_space(12.);
            for (docs, name) in [(false, general::tr(&self.language, "mail")), (true, general::tr(&self.language, "docs"))] {
                let name = if !docs && self.mail.unread_total > 0 {
                    format!("{name} ({})", self.mail.unread_total)
                } else {
                    name.to_owned()
                };
                let name = name.as_str();
                let active = docs == self.is_docs;
                let progress =
                    ui.ctx()
                        .animate_bool_with_time(egui::Id::new(("tab", docs)), active, 0.19);
                let b = egui::Button::new(
                    RichText::new(name)
                        .color(crate::mix(look::ink()..=C::WHITE, progress))
                        .size(15.),
                )
                .fill(crate::mix(look::bg()..=BLUE, progress))
                .corner_radius(18);
                let tab=ui.add_sized([if docs { 120. } else { 118. }, 36.], b);
                if tab.clicked()
                    && !active
                {
                    match self.docs.flush(&self.db) {
                        Ok(()) => {
                            self.is_docs = docs;
                            self.search.clear();
                            self.notice.clear();
                        }
                        Err(e) => self.notice = e.to_string(),
                    }
                }
            }
            ui.add_space(8.);
            let width = (ui.available_width() - 228.).clamp(90., 550.);
            let hint = if self.is_docs {
                general::tr(&self.language, "search_docs")
            } else {
                general::tr(&self.language, "search_mail")
            };
            let search_id = egui::Id::new("buscador_principal");
            if self.mail.focus_search_request {
                self.mail.focus_search_request = false;
                ui.ctx().memory_mut(|memory| memory.request_focus(search_id));
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .id(search_id)
                    .hint_text(hint)
                    .desired_width(width)
                    .margin(egui::Margin::symmetric(12, 9)),
            );
            if !self.search.is_empty() && ui.small_button("×").clicked() {
                self.search.clear();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_sized(
                        [128., 36.],
                        egui::Button::new(general::tr(&self.language, "settings")).corner_radius(18),
                    )
                    .on_hover_text("Apariencia, cuenta, datos y editor")
                    .clicked()
                {
                    self.settings_open = true;
                }
            });
        });
    }
    fn settings(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let mut open = true;
        let mut action = "";
        let mut connect = None;
        let mut remove=None;
        let account: String = self
            .db
            .query_row("SELECT me FROM active_profile WHERE id=1", [], |r| r.get(0))
            .unwrap_or_default();
        let dir = self
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        egui::Window::new(general::tr(&self.language, "settings"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(540.)
            .anchor(egui::Align2::CENTER_CENTER, [0., 0.])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(640.).show(ui, |ui| {
                    let heading = |ui: &mut egui::Ui, key: &str, lang: &str| {
                        ui.label(
                            RichText::new(general::tr(lang, key))
                                .size(11.)
                                .strong()
                                .color(look::muted()),
                        );
                        ui.add_space(2.);
                    };
                    heading(ui, "appearance", &self.language.clone());
                    look::switch(ui, &self.db);
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Idioma / Idioma / Language");
                        for (code, label) in
                            [("es", "Español"), ("ca", "Català"), ("en", "English")]
                        {
                            if ui
                                .selectable_label(self.language == code, label)
                                .clicked()
                            {
                                self.language = code.into();
                                let _ = general::set(&self.db, "language", code);
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Tamaño de la interfaz");
                        if ui
                            .add(egui::Slider::new(&mut self.scale, 0.8..=1.6).suffix("×"))
                            .changed()
                        {
                            let _ =
                                general::set(&self.db, "scale", &self.scale.to_string());
                            ctx.set_zoom_factor(self.scale);
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Q)) {
            self.quit(ctx,false);
            return;
        }
                        }
                    });
                    let mut alpha=look::transparency();
                    if ui.add_enabled(!self.contrast,egui::Slider::new(&mut alpha,0..=75).suffix("%").text("Transparencia del fondo")).changed(){
                        look::set_transparency(alpha);
                        if let Err(e)=general::set(&self.db,"glass_percent",&alpha.to_string()){self.notice=e.to_string();}
                        ctx.request_repaint();
                    }
                    ui.small("0 % deja el fondo opaco. El desenfoque depende del escritorio. Con contraste alto se desactiva la transparencia.");
                    if ui
                        .checkbox(&mut self.contrast, "Contraste alto")
                        .changed()
                    {
                        look::set_contrast(self.contrast);
                        let _ = general::set(
                            &self.db,
                            "contrast",
                            if self.contrast { "1" } else { "0" },
                        );
                        look::apply(ctx, look::dark());
                    }
                    ui.label(
                        RichText::new(
                            "Atajos: Ctrl+1 correo · Ctrl+2 documentos · Ctrl+F buscar · Ctrl+, configuración · Ctrl+S guardar · F1 ayuda",
                        )
                        .small()
                        .color(look::muted()),
                    );
                    ui.add_space(10.);
                    ui.separator();
                    ui.add_space(8.);
                    heading(ui, "account", &self.language.clone());
                    if account.is_empty() {
                        ui.label("Todavía no hay una cuenta activa.");
                    } else {
                        ui.label(format!("Cuenta activa: {account}"));
                    }
                    ui.label(
                        RichText::new(
                            "Puedes añadir otro buzón o conectar una cuenta de correo. Si activas recordar, las credenciales viven en el llavero del sistema, no en la base de Brisa.",
                        )
                        .small()
                        .color(look::muted()),
                    );
                    let mut external=general::get(&self.db,"external_images").as_deref()!=Some("0");
                    if ui.checkbox(&mut external,"Cargar imágenes externas al abrir correos").changed() {
                        if let Err(e)=general::set(&self.db,"external_images",if external {"1"} else {"0"}) {self.notice=e.to_string();}
                    }
                    ui.small("El remitente puede detectar la apertura. Si lo desactivas, se mantienen las excepciones de confianza.");
                    ui.add_space(8.);
                    ui.strong("Gestionar cuentas");
                    let profiles=self.db.prepare("SELECT email FROM profiles ORDER BY email").and_then(|mut q|q.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()).unwrap_or_default();
                    for email in profiles {
                        ui.horizontal_wrapped(|ui|{
                            ui.label(&email);
                            if ui.button("Conectar").clicked(){connect=Some(email.clone());}
                            if ui.button("Eliminar").clicked(){self.remove_email=Some(email.clone());}
                        });
                        if self.remove_email.as_ref()==Some(&email) {
                            ui.label("Se eliminarán los correos, borradores, contactos y cambios pendientes de esta cuenta en este equipo. El servidor y los documentos se conservan.");
                            if self.scheduler.busy(){ui.small("Espera a que termine la sincronización.");}
                            if ui.add_enabled(!self.scheduler.busy(),egui::Button::new("Confirmar eliminación local")).clicked(){remove=Some(email.clone());}
                            if ui.button("Cancelar").clicked(){self.remove_email=None;}
                        }
                    }
                    if look::action(ui,"+ Añadir correo").clicked() {
                        connect = Some(String::new());
                    }
                    ui.add_space(10.);
                    ui.separator();
                    ui.add_space(8.);
                    heading(ui, "data", &self.language.clone());
                    ui.label(
                        RichText::new(format!("Base local: {}", self.path.display()))
                            .small()
                            .color(look::muted()),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Copia sin cifrar (.sqlite)").clicked() {
                            action = "backup";
                        }
                        if ui.button("Mantenimiento de la base").clicked() {
                            action = "maintenance";
                        }
                        if ui.button("Ver registro").clicked() {
                            self.log_open = true;
                        }
                    });
                    ui.add_space(6.);
                    ui.label(RichText::new("COPIA CIFRADA").size(11.).strong());
                    ui.label(
                        RichText::new(
                            "Argon2id + XChaCha20-Poly1305. La contraseña no se guarda: sin ella la copia no se puede abrir.",
                        )
                        .small()
                        .color(look::muted()),
                    );
                    ui.horizontal(|ui| {
                        ui.label("Contraseña");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.backup_password)
                                .password(true)
                                .desired_width(220.),
                        );
                        if ui.button("Crear copia cifrada").clicked() {
                            action = "encrypted";
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Contraseña");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.restore_password)
                                .password(true)
                                .desired_width(220.),
                        );
                        if ui.button("Restaurar copia cifrada…").clicked() {
                            action = "restore";
                        }
                    });
                    ui.label(
                        RichText::new(
                            "La restauración se aplica al reiniciar Brisa y la base actual queda guardada como copia previa.",
                        )
                        .small()
                        .color(look::muted()),
                    );
                    ui.add_space(10.);
                    ui.separator();
                    ui.add_space(8.);
                    heading(ui, "general", &self.language.clone());
                    if ui.button("Salir de Brisa  ·  Ctrl+Q").clicked() {
                        action="quit";
                    }
                    if !self.can_hide {
                        ui.small("Esta sesión de Wayland no puede ocultar la ventana. Al cerrar, Brisa saldrá. Para usar la bandeja, activa XWayland y reinicia Brisa.");
                    }
                    ui.label(format!("Brisa {}", general::VERSION));
                    if self.updates.ui(ui,&self.db,&dir,&mut self.notice) {
                        action="install";
                    }
                    ui.add_space(10.);
                    ui.separator();
                    ui.add_space(8.);
                    heading(ui, "editor", &self.language.clone());
                    ui.label("El autoguardado está siempre activo: los cambios se guardan solos y no hay que pulsar Guardar.");
                    ui.label(
                        RichText::new(
                            "Documentos en páginas con tamaño, orientación, márgenes, encabezado y pie configurables. Corrector sin conexión en español, English, català, euskara, français y Deutsch, con diccionario personal.",
                        )
                        .small()
                        .color(look::muted()),
                    );
                    ui.label(
                        RichText::new(format!(
                            "Arrastra imágenes PNG o JPEG al editor. Hay {} familias tipográficas incluidas y se incrustan en el PDF.",
                            crate::fonts::FACES.len()
                        ))
                        .small()
                        .color(look::muted()),
                    );
                });
            });
        if self.log_open {
            let mut log_open = true;
            egui::Window::new("Registro de Brisa")
                .open(&mut log_open)
                .default_width(640.)
                .resizable(true)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(
                            "Solo eventos de la app: sin credenciales ni contenido de correos o documentos.",
                        )
                        .small()
                        .color(look::muted()),
                    );
                    egui::ScrollArea::vertical().max_height(420.).show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(general::read_log(&dir)).monospace().size(12.),
                            )
                            .selectable(true),
                        );
                    });
                    if ui.button("Exportar registro").clicked() {
                        if let Some(dest) = rfd::FileDialog::new()
                            .set_file_name("brisa-registro.txt")
                            .save_file()
                        {
                            self.notice = match std::fs::write(&dest, general::read_log(&dir)) {
                                Ok(()) => format!("Registro guardado en {}", dest.display()),
                                Err(e) => format!("No se pudo guardar el registro. {e}"),
                            };
                        }
                    }
                });
            self.log_open = log_open;
        }
        match action {
            "backup" => {
                let name = format!(
                    "brisa-{}.sqlite",
                    chrono::Local::now().format("%Y-%m-%d-%H%M%S")
                );
                if let Some(dest) = rfd::FileDialog::new().set_file_name(name).save_file() {
                    self.notice = match self
                        .flush()
                        .and_then(|_| backup(&self.db, &self.path, &dest))
                    {
                        Ok(()) => format!("Copia guardada en {}", dest.display()),
                        Err(e) => format!("No se pudo guardar la copia. {e}"),
                    };
                }
            }
            "encrypted" => {
                let name = format!(
                    "brisa-{}.brisa-backup",
                    chrono::Local::now().format("%Y-%m-%d-%H%M%S")
                );
                if let Some(dest) = rfd::FileDialog::new()
                    .add_filter("Copia cifrada de Brisa", &["brisa-backup"])
                    .set_file_name(name)
                    .save_file()
                {
                    let password = std::mem::take(&mut self.backup_password);
                    self.notice = match self
                        .flush()
                        .and_then(|_| general::export_encrypted(&self.db, &dest, &password))
                    {
                        Ok(()) => {
                            general::log_event(&dir, "Copia cifrada creada");
                            format!("Copia cifrada guardada en {}", dest.display())
                        }
                        Err(e) => format!("No se pudo crear la copia cifrada. {e}"),
                    };
                }
            }
            "restore" => {
                if let Some(source) = rfd::FileDialog::new()
                    .add_filter("Copia cifrada de Brisa", &["brisa-backup"])
                    .pick_file()
                {
                    let password = std::mem::take(&mut self.restore_password);
                    self.notice = match self
                        .flush()
                        .and_then(|_| general::stage_restore(&dir, &source, &password))
                    {
                        Ok(_) => {
                            "Restauración preparada. Reinicia Brisa para aplicarla; la base actual quedará guardada como copia previa."
                                .into()
                        }
                        Err(e) => format!("No se pudo preparar la restauración. {e}"),
                    };
                }
            }
            "maintenance" => {
                self.notice = match self.flush().and_then(|_| general::maintenance(&self.db)) {
                    Ok(report) => {
                        general::log_event(&dir, "Mantenimiento de base completado");
                        report
                    }
                    Err(e) => format!("Mantenimiento no completado. {e}"),
                };
            }
            "install" => self.quit(ctx,true),
            "quit" => self.quit(ctx,false),
            _ => {}
        }
        if let Some(email)=remove {
            self.remove_email=None;
            match account::remove_local(&self.db,&email) {
                Ok(has)=>{
                    self.has_account=has;
                    self.mail=Default::default();
                    self.scheduler.status.remove(&email);
                    self.notice="Cuenta eliminada del equipo".into();
                    if !has { connect=Some(String::new()); }
                }
                Err(e)=>self.notice=format!("No se pudo eliminar: {e}"),
            }
        }
        if let Some(email) = connect {
            let mut setup = setup::Setup::default();
            setup.email = email;
            self.setup = Some(setup);
            self.settings_open = false;
            ctx.request_repaint();
        } else {
            self.settings_open = open;
        }
    }
}
impl eframe::App for Brisa {
    fn clear_color(&self, _: &egui::Visuals) -> [f32;4] { [0.;4] }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        ctx.set_zoom_factor(self.scale);
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Q)) {
            self.quit(ctx,false);
            return;
        }
        if let Some(dir)=self.path.parent() {
            self.updates.tick(ctx,dir,&mut self.notice);
        }
        let (ctrl_1, ctrl_2, ctrl_f, ctrl_comma, ctrl_s, f1) = ctx.input(|i| {
            (
                i.modifiers.command && i.key_pressed(egui::Key::Num1),
                i.modifiers.command && i.key_pressed(egui::Key::Num2),
                i.modifiers.command && i.key_pressed(egui::Key::F),
                i.modifiers.command && i.key_pressed(egui::Key::Comma),
                i.modifiers.command && i.key_pressed(egui::Key::S),
                i.key_pressed(egui::Key::F1),
            )
        });
        if ctrl_1 || ctrl_2 {
            match self.docs.flush(&self.db) {
                Ok(()) => {
                    self.is_docs = ctrl_2;
                    self.search.clear();
                }
                Err(e) => self.notice = e.to_string(),
            }
        }
        if ctrl_f {
            ctx.memory_mut(|memory| {
                memory.request_focus(egui::Id::new("buscador_principal"))
            });
        }
        if ctrl_comma {
            self.settings_open = true;
        }
        if ctrl_s {
            self.notice = match self.flush() {
                Ok(()) => "Guardado.".into(),
                Err(e) => format!("No se pudo guardar. {e}"),
            };
        }
        if f1 {
            self.help_open = true;
        }
        if self.help_open {
            let mut open = true;
            egui::Window::new("Ayuda y atajos")
                .open(&mut open)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label("Ctrl+Q · Salir de Brisa");
                    ui.label("Ctrl+1 · Correo");
                    ui.label("Ctrl+2 · Documentos");
                    ui.label("Ctrl+F · Buscar");
                    ui.label("Ctrl+, · Configuración");
                    ui.label("Ctrl+S · Guardar ahora");
                    ui.label("Correo: C redactar · J/K navegar · Enter abrir · E archivar · U leído/no leído · S destacar · R responder · A responder a todos · F reenviar · Supr papelera");
                    ui.label("Documentos: paneles Buscar, Esquema, Página, Comentarios y Referencias en la barra del editor.");
                });
            self.help_open = open;
        }
        if self.mail.settings_loaded {
            self.desktop.set_enabled(self.mail.tray_enabled);
            self.desktop.set_unread(self.mail.unread_total);
            let title = if self.mail.unread_total > 0 {
                format!("Brisa ({})", self.mail.unread_total)
            } else {
                "Brisa".to_owned()
            };
            if title != self.last_title {
                self.last_title = title.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
            }
        }
        let tray_action=self.desktop.poll(ctx);
        self.updates.tray(ctx,self.can_hide && self.desktop.ready(),tray_action.is_some());
        if let Some(action) = tray_action {
            match action {
                desktop::TrayAction::Open => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                desktop::TrayAction::Compose => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    self.is_docs = false;
                    self.mail.compose_request = true;
                }
                desktop::TrayAction::Refresh => self.mail.force_sync=Some("*".into()),
                desktop::TrayAction::Quit => {
                    self.quit(ctx,false);
                    return;
                }
            }
        }
        let events = if self.mail.settings_loaded {
            std::mem::take(&mut self.scheduler.events)
        } else {
            Vec::new()
        };
        for event in events {
            if self.mail.settings_loaded && self.mail.notifications_enabled {
                notify_event(event);
            }
        }
        if let Some(me) = self.mail.force_sync.take() {
            if me=="*" {
                if let Err(e)=self.db.execute("UPDATE mail_outbox SET next_try='' WHERE state='error'",[]) {self.notice=e.to_string();}
            }
            self.scheduler.refresh(&me);
        }
        if self.scheduler.tick(ctx, &self.db, &self.path) {
            self.mail.invalidate();
        }
        self.mail.sync_status = self.scheduler.status.clone();
        if let Some(setup) = self.setup.as_mut() {
            egui::TopBottomPanel::top("appearance")
                .exact_height(50.)
                .show_separator_line(false)
                .show(ctx, |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        look::switch(ui, &self.db)
                    });
                });
            if let Some(done) = setup.show(ctx, &self.db, self.has_account) {
                if done {
                    self.scheduler
                        .refresh(&setup.email.trim().to_ascii_lowercase());
                    self.has_account = true;
                    self.search.clear();
                    self.mail = Default::default();
                    self.notice =
                        if setup::session(&setup.email.trim().to_ascii_lowercase()).is_some() {
                            "Cuenta conectada. Sincronización automática activada.".into()
                        } else {
                            String::new()
                        };
                }
                self.setup = None;
                ctx.request_repaint();
            }
            return;
        }
        if !self.quit_requested && ctx.input(|i| i.viewport().close_requested()) {
            if self.can_hide && self.mail.close_to_tray && self.desktop.ready() {
                match self.flush() {
                    Ok(()) => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    }
                    Err(e) => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                        self.notice = format!("No se pudo completar el cierre. {e}");
                    }
                }
            } else {
                match self.flush().and_then(|_|self.updates.apply(false)) {
                    Ok(()) => {
                        if let Some(dir) = self.path.parent() {
                            general::mark_session_clean(dir);
                        }
                    }
                    Err(e) => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                        self.notice = format!("No se pudo completar el cierre. {e}");
                    }
                }
            }
        }
        look::backdrop(ctx);
        egui::TopBottomPanel::top("cabecera")
            .exact_height(66.)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(if look::contrast(){look::bg()}else{C::TRANSPARENT})
                    .inner_margin(egui::Margin::symmetric(12, 6)),
            )
            .show(ctx, |ui| {
                look::glass(false).inner_margin(egui::Margin::symmetric(12,0)).show(ui,|ui|{
                    ui.set_height(52.);
                    self.header(ui)
                });
            });
        self.settings(ctx);
        if !self.notice.is_empty() {
            egui::TopBottomPanel::bottom("mensajes")
                .frame(egui::Frame::new().fill(INK).inner_margin(8))
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button(general::tr(&self.language, "close")).clicked() {
                            self.notice.clear();
                        }
                        ui.colored_label(C::WHITE, &self.notice);
                    });
                });
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(if look::contrast(){look::bg()}else{C::TRANSPARENT})
                    .inner_margin(egui::Margin {
                        left: 12,
                        right: 16,
                        top: 4,
                        bottom: 14,
                    }),
            )
            .show(ctx, |ui| {
                transition(ui, self.is_docs);
                if self.is_docs {
                    self.docs.show(ui, &self.db, &self.search, &mut self.notice)
                } else {
                    self.mail.show(ui, &self.db, &self.search, &mut self.notice);
                    if let Some(email) = self.mail.setup_request.take() {
                        let mut setup = setup::Setup::default();
                        setup.email = email;
                        self.setup = Some(setup);
                        ctx.request_repaint();
                    }
                }
            });
    }
}

fn main() -> Result<()> {
    let dir = std::env::var_os("BRISA_DATA")
        .map(PathBuf::from)
        .or_else(|| {
            if cfg!(windows) {
                std::env::var_os("LOCALAPPDATA")
                    .map(|v| PathBuf::from(v).join("Brisa").join("datos"))
            } else {
                std::env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .or_else(|| {
                        std::env::var_os("HOME").map(|v| PathBuf::from(v).join(".local/share"))
                    })
                    .map(|p| p.join("brisa"))
            }
        })
        .unwrap_or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|dir| dir.join("datos")))
                .unwrap_or_else(|| PathBuf::from("datos"))
        });
    std::fs::create_dir_all(&dir)?;
    let dir = dir.canonicalize()?;
    let path = dir.join("brisa.sqlite");
    let restored = general::apply_staged_restore(&dir, &path).unwrap_or(false);
    let recovered = general::mark_session_start(&dir);
    let db = open(&path)?;
    let language = general::language(&db);
    let scale = general::get(&db, "scale")
        .and_then(|value| value.parse::<f32>().ok())
        .unwrap_or(1.)
        .clamp(0.8, 1.6);
    let contrast = general::get(&db, "contrast").as_deref() == Some("1");
    look::set_contrast(contrast);
    look::set_transparency(general::get(&db,"glass_percent").and_then(|v|v.parse().ok()).unwrap_or(50));
    general::log_event(&dir, "Brisa iniciado");

    let autostart=std::env::args_os().any(|a|a=="--autostart");
    if !autostart {account::restore_sessions(&db);}
    let has_account = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM active_profile WHERE id=1)",
        [],
        |r| r.get::<_, bool>(0),
    )?;
    let mut app=Brisa {
        updates: updater::Updates::new(&db,has_account),
        db,
        path,
        has_account,
        setup: (!has_account).then(setup::Setup::default),
        scheduler: sync::Scheduler::on_launch(autostart),
        desktop: Default::default(),
        quit_requested: false,
        can_hide:true,
        last_title: String::new(),
        mail: Default::default(),
        docs: Default::default(),
        is_docs: false,
        remove_email: None,
        settings_open: false,
        search: String::new(),
        notice: if restored {
            "Base restaurada desde la copia cifrada. La anterior quedó guardada como copia previa."
                .into()
        } else if recovered {
            "Brisa se cerró de forma inesperada la última vez. Tus datos se han recuperado desde la base local."
                .into()
        } else {
            String::new()
        },
        language,
        scale,
        contrast,
        backup_password: String::new(),
        restore_password: String::new(),
        log_open: false,
        help_open: false,
    };
    #[cfg(target_os="linux")]
    if app.start_in_tray()? {return Ok(());}
    #[cfg(target_os="linux")]
    let prefer_x11 = {
        // winit no implementa set_visible en Wayland. Comprobar la conexión
        // antes de elegir XWayland para no impedir el inicio sin servidor X.
        let hypr = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
            || std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_ascii_lowercase().contains("hyprland");
        let tray = general::get(&app.db,"start_minimized").as_deref()==Some("1") ||
            app.db.query_row("SELECT EXISTS(SELECT 1 FROM mail_settings WHERE key='close_to_tray' AND value='1')",
                [],|r|r.get::<_,bool>(0)).unwrap_or(false);
        (hypr || tray) && std::env::var_os("DISPLAY").is_some() && x11rb::connect(None).is_ok()
    };
    let opts = eframe::NativeOptions {
        #[cfg(target_os="linux")]
        event_loop_builder: Some(Box::new(move |builder| {
            use winit::platform::x11::EventLoopBuilderExtX11;
            if prefer_x11 { builder.with_x11(); }
        })),
        viewport: egui::ViewportBuilder::default()
            .with_transparent(true)
            .with_icon(look::icon())
            .with_inner_size([1240., 790.])
            .with_min_inner_size([900., 600.]),
        ..Default::default()
    };
    eframe::run_native(
        "Brisa",
        opts,
        Box::new(move |cc| {
            theme(&cc.egui_ctx);
            look::apply(&cc.egui_ctx, look::saved(&app.db));
            #[cfg(target_os="linux")]
            {
                use winit::raw_window_handle::{HasWindowHandle,RawWindowHandle};
                app.can_hide=matches!(cc.window_handle().map(|h|h.as_raw()),Ok(RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_)));
                app.desktop.attach(&cc.egui_ctx);
            }
            Ok(Box::new(app))

        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

#[test]
fn copia_y_recuperacion() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("original.sqlite");
    let dst = tmp.path().join("copia.sqlite");
    let db = open(&src)?;
    api(&db, "/api/account", Some(serde_json::json!({"me":"hugo"})))?;
    api(
        &db,
        "/api/docs",
        Some(serde_json::json!({"html":"<b>Datos</b>"})),
    )?;
    backup(&db, &src, &dst)?;
    let restored = open(&dst)?;
    assert_eq!(api(&restored, "/api/docs/1", None)?["html"], "<b>Datos</b>");
    assert_eq!(api(&restored, "/api/mail", None)?["me"], "hugo@local");
    Ok(())
}
fn mix(range: std::ops::RangeInclusive<C>, t: f32) -> C {
    egui::lerp(
        egui::Rgba::from(*range.start())..=egui::Rgba::from(*range.end()),
        t,
    )
    .into()
}
