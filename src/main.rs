#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod docs;
mod canvas;
mod mailview;
mod editor;
mod fonts;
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
    tx.commit()?;
    Ok(db)
}

// Despacho local entre módulos. No hay servidor ni sockets de escucha.
fn api(db: &Connection, path: &str, body: Option<Value>) -> Result<Value> {
    if path == "/api/docx" {
        return word::convert(body.as_ref().context("Falta el documento")?);
    }

    let run = |conn: &Connection| {
        if path.starts_with("/api/docs") || path.starts_with("/api/history/") {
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
    mail: inbox::Inbox,
    docs: library::Library,
    is_docs: bool,
    settings_open: bool,
    search: String,
    notice: String,
}

fn theme(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    crate::fonts::install(&mut fonts);
    ctx.set_fonts(fonts);
}
impl Brisa {
    fn flush(&mut self) -> Result<()> {
        self.docs.flush(&self.db)?;
        self.mail.flush(&self.db)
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
            for (docs, name) in [(false, "Correo"), (true, "Documentos")] {
                let active = docs == self.is_docs;
                let progress =
                    ui.ctx()
                        .animate_bool_with_time(egui::Id::new(("tab", name)), active, 0.19);
                let b = egui::Button::new(
                    RichText::new(name)
                        .color(crate::mix(look::ink()..=C::WHITE, progress))
                        .size(15.),
                )
                .fill(crate::mix(look::bg()..=BLUE, progress))
                .corner_radius(10);
                if ui
                    .add_sized([if docs { 120. } else { 90. }, 36.], b)
                    .clicked()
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
            let width = (ui.available_width() - 330.).clamp(110., 550.);
            let hint = if self.is_docs {
                "Buscar documentos"
            } else {
                "Buscar en el correo"
            };
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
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
                        egui::Button::new("Configuración").corner_radius(10),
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
        let mut make_backup = false;
        let mut connect = None;
        let account: String = self
            .db
            .query_row("SELECT me FROM active_profile WHERE id=1", [], |r| r.get(0))
            .unwrap_or_default();
        egui::Window::new("Configuración")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(480.)
            .anchor(egui::Align2::CENTER_CENTER, [0., 0.])
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("APARIENCIA")
                        .size(11.)
                        .strong()
                        .color(look::muted()),
                );
                ui.add_space(2.);
                look::switch(ui, &self.db);
                ui.add_space(10.);
                ui.separator();
                ui.add_space(8.);
                ui.label(
                    RichText::new("CUENTA Y CORREO")
                        .size(11.)
                        .strong()
                        .color(look::muted()),
                );
                if account.is_empty() {
                    ui.label("Todavía no hay una cuenta activa.");
                } else {
                    ui.label(format!("Cuenta activa: {account}"));
                }
                ui.label(
                    RichText::new(
                        "Puedes añadir otro buzón o conectar una cuenta de correo. Las contraseñas solo se conservan durante esta sesión.",
                    )
                    .small()
                    .color(look::muted()),
                );
                if ui.button("Añadir o conectar correo").clicked() {
                    connect = Some(account.clone());
                }
                ui.add_space(10.);
                ui.separator();
                ui.add_space(8.);
                ui.label(
                    RichText::new("DATOS Y COPIAS")
                        .size(11.)
                        .strong()
                        .color(look::muted()),
                );
                ui.label(
                    RichText::new(format!("Base local: {}", self.path.display()))
                        .small()
                        .color(look::muted()),
                );
                ui.label(RichText::new("La base y las copias contienen mensajes y documentos sin cifrar.").small().color(look::muted()));
                if ui.button("Crear copia de seguridad").clicked() {
                    make_backup = true;
                }
                ui.add_space(10.);
                ui.separator();
                ui.add_space(8.);
                ui.label(
                    RichText::new("EDITOR Y DOCUMENTOS")
                        .size(11.)
                        .strong()
                        .color(look::muted()),
                );
                ui.label("El autoguardado está siempre activo: los cambios se guardan solos y no hay que pulsar Guardar.");
                ui.label(
                    RichText::new(
                        "Los documentos se editan en páginas A4 numeradas. El panel Corrector pone el idioma de cada documento (español, English, català, euskara, français o Deutsch) y subraya los errores sin conexión.",
                    )
                    .small()
                    .color(look::muted()),
                );
                ui.label(
                    RichText::new(format!(
                        "Arrastra imágenes PNG o JPEG al editor y muévelas libremente con el ratón. Hay {} familias tipográficas incluidas.",
                        crate::fonts::FACES.len()
                    ))
                    .small()
                    .color(look::muted()),
                );
            });
        if make_backup {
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
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if let Some(me) = self.mail.force_sync.take() {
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
        if ctx.input(|i| i.viewport().close_requested()) {
            if let Err(e) = self.flush() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.notice = format!("Hay cambios pendientes de guardar. {e}");
            }
        }
        egui::TopBottomPanel::top("cabecera")
            .exact_height(66.)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(look::bg())
                    .inner_margin(egui::Margin::symmetric(18, 0)),
            )
            .show(ctx, |ui| self.header(ui));
        self.settings(ctx);
        if !self.notice.is_empty() {
            egui::TopBottomPanel::bottom("mensajes")
                .frame(egui::Frame::new().fill(INK).inner_margin(8))
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Cerrar").clicked() {
                            self.notice.clear();
                        }
                        ui.colored_label(C::WHITE, &self.notice);
                    });
                });
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(look::bg())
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
    let path = dir.canonicalize()?.join("brisa.sqlite");
    let db = open(&path)?;
    let has_account = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM active_profile WHERE id=1)",
        [],
        |r| r.get::<_, bool>(0),
    )?;
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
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
            look::apply(&cc.egui_ctx, look::saved(&db));
            Ok(Box::new(Brisa {
                db,
                path,
                has_account,
                setup: (!has_account).then(setup::Setup::default),
                scheduler: Default::default(),
                mail: Default::default(),
                docs: Default::default(),
                is_docs: false,
                settings_open: false,
                search: String::new(),
                notice: String::new(),
            }))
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
