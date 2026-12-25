use crate::general::{self, VERSION};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use reqwest::blocking::Client;
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    time::{Duration, Instant},
};

const BASE: &str = "https://raw.githubusercontent.com/huguitozz/Brisa/main/downloads";

#[derive(Clone)]
struct Release {
    version: String,
    notes: String,
    parts: u64,
}

fn release(json: &serde_json::Value, current: &str) -> Result<Option<Release>> {
    let v = json["tag_name"]
        .as_str()
        .context("Versión no disponible")?
        .trim_start_matches('v');
    ensure!(
        v.split('.').count() == 3
            && v.split('.').all(|n| !n.is_empty()
                && n.bytes().all(|c| c.is_ascii_digit())
                && n.parse::<u32>().is_ok()),
        "Versión no válida"
    );
    let parts = json["parts"].as_u64().unwrap_or(3);
    ensure!((1..=16).contains(&parts), "Número de partes no válido");
    Ok(general::is_newer(v, current).then(|| Release {
        version: v.into(),
        parts,
        notes: json["body"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(500)
            .collect(),
    }))
}

struct Package {
    path: PathBuf,
    sha: String,
    version: String,
}

fn hash(path: &Path) -> Result<String> {
    let mut sha = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

fn deb() -> bool {
    std::env::current_exe().is_ok_and(|p| p == Path::new("/usr/bin/brisa"))
}

fn download(client: &Client, dir: &Path, r: &Release, progress: impl Fn(u64)) -> Result<Package> {
    let v = &r.version;
    let name = if cfg!(windows) {
        "Brisa-Instalar-x64.exe".into()
    } else if deb() {
        format!("brisa_{v}_amd64.deb")
    } else {
        format!("brisa-{v}-linux-x86_64.tar.xz")
    };
    let base = format!("{BASE}/v{v}");
    let sums = client
        .get(format!("{base}/SHA256SUMS"))
        .send()?
        .error_for_status()?
        .text()?;
    let sha = sums
        .lines()
        .find_map(|l| {
            l.split_once("  ")
                .filter(|(_, n)| *n == name)
                .map(|(h, _)| h)
        })
        .context("No se encontró la suma del instalador")?;
    ensure!(
        sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
        "SHA-256 no válido"
    );
    fs::create_dir_all(dir)?;
    let path = dir.join(&name);
    if hash(&path).ok().as_deref() != Some(sha) {
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        for i in 0..r.parts {
            progress(i + 1);
            let response = client
                .get(format!("{base}/chunks/{name}.part{i:02}"))
                .send()?
                .error_for_status()?;
            let bytes = std::io::copy(&mut response.take(16_000_001), file.as_file_mut())?;
            ensure!((1..=16_000_000).contains(&bytes), "Parte dañada");
        }
        file.flush()?;
        ensure!(
            hash(file.path())? == sha,
            "Descarga dañada. Vuelve a intentarlo."
        );
        file.persist(&path)?;
    }
    Ok(Package {
        path,
        sha: sha.into(),
        version: v.clone(),
    })
}

impl Package {
    fn install(&self) -> Result<()> {
        ensure!(hash(&self.path)? == self.sha, "El instalador ha cambiado");
        #[cfg(windows)]
        {
            Command::new(&self.path)
                .args(["/S", "/BRISAUPDATE"])
                .spawn()?;
        }
        #[cfg(not(windows))]
        {
            if deb() {
                Command::new("xdg-open").arg(&self.path).spawn()?;
                return Ok(());
            }
            return self.replace_linux(&std::env::current_exe()?);
        }
        #[cfg(windows)]
        Ok(())
    }

    #[cfg(not(windows))]
    fn replace_linux(&self, exe: &Path) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        ensure!(exe.is_file(), "No se encuentra el ejecutable instalado");
        let mut tmp =
            tempfile::NamedTempFile::new_in(exe.parent().context("Ruta de instalación")?)?;
        let result = Command::new("/usr/bin/tar")
            .env_remove("TAR_OPTIONS")
            .arg("-xJOf")
            .arg(&self.path)
            .arg("brisa/bin/brisa")
            .stdout(tmp.reopen()?)
            .status()?;
        ensure!(
            result.success() && tmp.as_file().metadata()?.len() > 0,
            "No se pudo extraer Brisa"
        );
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
        tmp.as_file().sync_all()?;
        tmp.persist(exe)?;
        Ok(())
    }
}

enum Event {
    Checked(Option<Release>),
    Progress(u64),
    Ready(Package),
    Error(String),
}

pub struct Updates {
    auto: bool,
    startup: bool,
    minimized: bool,
    next: Instant,
    hide_until: Option<Instant>,
    rx: Option<mpsc::Receiver<Event>>,
    available: Option<Release>,
    ready: Option<Package>,
    status: String,
    manual: bool,
    downloading: bool,
}

fn enabled(db: &Connection, key: &str) -> bool {
    general::get(db, key).as_deref() == Some("1")
}

impl Updates {
    pub fn new(db: &Connection, has_account: bool) -> Self {
        let startup = enabled(db, "startup");
        let minimized = enabled(db, "start_minimized");
        let hide =
            startup && minimized && has_account && std::env::args_os().any(|a| a == "--autostart");
        Self {
            auto: !enabled(db, "disable_updates"),
            startup,
            minimized,
            next: Instant::now(),
            hide_until: hide.then(|| Instant::now() + Duration::from_secs(8)),
            rx: None,
            available: None,
            ready: None,
            status: String::new(),
            manual: false,
            downloading: false,
        }
    }
    #[cfg(target_os = "linux")]
    pub fn take_tray_start(&mut self) -> bool {
        self.hide_until.take().is_some()
    }

    pub fn tray(&mut self, ctx: &egui::Context, ready: bool, opened: bool) {
        if let Some(deadline) = self.hide_until {
            if opened
                || Instant::now() > deadline
                || ctx.input(|i| {
                    i.pointer.any_pressed()
                        || i.events
                            .iter()
                            .any(|e| matches!(e, egui::Event::Key { .. }))
                })
            {
                self.hide_until = None;
            } else if ready {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                self.hide_until = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(150));
            }
        }
    }
    fn start(&mut self, ctx: &egui::Context, dir: &Path, manual: bool, item: Option<Release>) {
        if self.rx.is_some() {
            return;
        }
        self.manual = manual;
        self.next = Instant::now() + Duration::from_secs(6 * 3600);
        self.downloading = item.is_some();
        self.status = if self.downloading {
            "Preparando descarga…"
        } else {
            "Buscando actualizaciones…"
        }
        .into();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let dir = dir.join("actualizaciones");
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let run = || -> Result<Event> {
                let client = Client::builder()
                    .user_agent(format!("Brisa/{VERSION}"))
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(90))
                    .build()?;
                if let Some(r) = item {
                    return Ok(Event::Ready(download(&client, &dir, &r, |i| {
                        let _ = tx.send(Event::Progress(i));
                        ctx.request_repaint();
                    })?));
                }
                let json = client
                    .get(format!("{BASE}/latest.json"))
                    .timeout(Duration::from_secs(15))
                    .send()?
                    .error_for_status()?
                    .json()?;
                Ok(Event::Checked(release(&json, VERSION)?))
            };
            let _ = tx.send(run().unwrap_or_else(|e| Event::Error(e.to_string())));
            ctx.request_repaint();
        });
    }
    pub fn tick(&mut self, ctx: &egui::Context, dir: &Path, notice: &mut String) {
        if self.auto && self.rx.is_none() && Instant::now() >= self.next {
            self.start(ctx, dir, false, None);
        }
        if self.auto {
            ctx.request_repaint_after(self.next.saturating_duration_since(Instant::now()));
        }
        while let Some(rx) = &self.rx {
            let event = match rx.try_recv() {
                Ok(e) => e,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(_) => Event::Error("Se interrumpió la actualización".into()),
            };
            if let Event::Progress(i) = event {
                self.status = format!(
                    "Descargando parte {i} de {}…",
                    self.available.as_ref().map_or(3, |r| r.parts)
                );
                continue;
            }
            self.rx = None;
            match event {
                Event::Checked(info) => {
                    self.available = info.clone();
                    if let Some(r) = info {
                        self.status = format!("Brisa {} disponible", r.version);
                        if self.ready.as_ref().is_none_or(|p| p.version != r.version) {
                            self.ready = None;
                            if self.auto {
                                self.start(ctx, dir, self.manual, Some(r));
                            }
                        }
                    } else {
                        self.ready = None;
                        self.status = "Brisa está actualizada.".into();
                    }
                }
                Event::Ready(pkg) => {
                    self.status = format!("Brisa {} descargada y verificada.", pkg.version);
                    self.ready = Some(pkg);
                    *notice = self.status.clone();
                }
                Event::Error(e) => {
                    self.status = format!("Error de actualización. {e}");
                    self.next = Instant::now() + Duration::from_secs(1800);
                    ctx.request_repaint_after(Duration::from_secs(1800));
                    if self.manual {
                        *notice = self.status.clone();
                    }
                }
                Event::Progress(_) => unreachable!(),
            }
        }
    }
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        db: &Connection,
        dir: &Path,
        notice: &mut String,
    ) -> bool {
        if ui
            .checkbox(&mut self.startup, "Iniciar Brisa al iniciar sesión")
            .changed()
        {
            if let Err(e) = crate::startup::register(self.startup)
                .and_then(|_| general::set(db, "startup", if self.startup { "1" } else { "0" }))
            {
                self.startup = !self.startup;
                *notice = format!("No se pudo cambiar el inicio automático. {e}");
            }
        }
        if ui
            .add_enabled(
                self.startup,
                egui::Checkbox::new(&mut self.minimized, "Iniciar en la bandeja del sistema"),
            )
            .changed()
        {
            if let Err(e) = general::set(
                db,
                "start_minimized",
                if self.minimized { "1" } else { "0" },
            ) {
                self.minimized = !self.minimized;
                *notice = e.to_string();
            }
        }
        if self.startup && self.minimized {
            ui.small("Si la bandeja está desactivada o no está disponible, se abrirá la ventana.");
        }
        ui.separator();
        if ui
            .checkbox(&mut self.auto, "Actualizaciones automáticas")
            .changed()
        {
            if let Err(e) = general::set(db, "disable_updates", if self.auto { "0" } else { "1" }) {
                self.auto = !self.auto;
                *notice = e.to_string();
            }
            self.next = Instant::now();
        }
        ui.small(if deb() {"El gestor del sistema pedirá permiso para instalar el paquete DEB."}
            else {"Con la opción activa, Brisa comprueba al abrir y cada 6 horas, descarga e instala al salir."});
        let mut quit = false;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.rx.is_none(),
                    egui::Button::new("Comprobar actualizaciones"),
                )
                .clicked()
            {
                self.start(ui.ctx(), dir, true, None);
            }
            if self.rx.is_some() {
                ui.spinner();
            }
            if let Some(pkg) = &self.ready {
                if ui
                    .button(if deb() {
                        "Abrir instalador"
                    } else {
                        "Salir e instalar"
                    })
                    .clicked()
                {
                    if deb() {
                        if let Err(e) = pkg.install() {
                            *notice = e.to_string();
                        }
                    } else {
                        quit = true;
                    }
                }
            } else if let Some(r) = self.available.clone() {
                if ui
                    .add_enabled(
                        self.rx.is_none(),
                        egui::Button::new(format!("Descargar {}", r.version)),
                    )
                    .clicked()
                {
                    self.start(ui.ctx(), dir, true, Some(r));
                }
            }
        });
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
        if let Some(r) = &self.available {
            ui.small(&r.notes);
        }
        if let Some(pkg) = &self.ready {
            ui.small(format!("Paquete verificado · {}", pkg.path.display()));
        }
        quit
    }
    pub fn apply(&mut self, explicit: bool) -> Result<()> {
        if !deb() && (self.auto || explicit) {
            if let Some(pkg) = self.ready.take() {
                if let Err(e) = pkg.install() {
                    self.status = format!("No se pudo instalar. {e}");
                    return Err(e);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_new_numeric_releases() {
        for v in ["../../bad", "1.6.10/bad", "v1.7", "v1.7.0-beta"] {
            assert!(release(&json!({"tag_name":v}), "1.6.9").is_err());
        }
        assert!(
            release(&json!({"tag_name":"v1.6.9"}), "1.6.9")
                .unwrap()
                .is_none()
        );
        assert!(
            release(&json!({"tag_name":"v1.6.10"}), "1.6.9")
                .unwrap()
                .is_some()
        );
        assert!(release(&json!({"tag_name":"v1.7.0","parts":0}), "1.6.9").is_err());
    }

    #[test]
    fn reject_modified_package() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("installer");
        fs::write(&path, b"expected")?;
        let pkg = Package {
            sha: hash(&path)?,
            path,
            version: "2".into(),
        };
        fs::write(&pkg.path, b"tampered")?;
        assert!(pkg.install().is_err());
        Ok(())
    }

    #[cfg(not(windows))]
    #[test]
    #[ignore = "Prueba de integración con el repositorio de descargas"]
    fn public_linux_update() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut builder = Client::builder().redirect(reqwest::redirect::Policy::none());
        if let Some(cert) = std::env::var_os("CODEX_PROXY_CERT") {
            builder =
                builder.add_root_certificate(reqwest::Certificate::from_pem(&fs::read(cert)?)?);
        }
        let client = builder.build()?;
        let r = Release {
            version: VERSION.into(),
            parts: 3,
            notes: String::new(),
        };
        let pkg = download(&client, dir.path(), &r, |_| {})?;
        let exe = dir.path().join("brisa");
        fs::write(&exe, b"old")?;
        pkg.replace_linux(&exe)?;
        assert_eq!(hash(&exe)?, hash(Path::new("target/release/brisa"))?);
        Ok(())
    }
}
