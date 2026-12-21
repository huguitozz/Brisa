use crate::provider::Provider;
use crate::{BLUE, api, look, mail};
use eframe::egui::{self, Color32 as C, RichText, vec2};
use rusqlite::Connection;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, mpsc},
    time::Duration,
};

#[derive(Clone, Default)]
pub struct Account {
    pub email: String,
    pub password: String,
    pub imap: String,
    pub smtp: String,
    pub port: u16,
    pub imap_user: String,
    /// `password` u `oauth`.
    pub auth_kind: String,
    pub access_token: String,
    pub refresh_token: String,
    pub token_expiry: i64,
    pub oauth_client_id: String,
    pub oauth_auth_url: String,
    pub oauth_token_url: String,
    pub oauth_scopes: String,
    pub oauth_redirect: String,
    pub remember: bool,
    pub provider: String,
}
impl Account {
    pub fn oauth(&self) -> bool {
        self.auth_kind == "oauth"
    }
    pub fn credential(&self) -> (String, String) {
        if self.oauth() {
            (self.email.clone(), self.access_token.clone())
        } else {
            (self.imap_user.clone(), self.password.clone())
        }
    }
    pub fn smtp_credential(&self) -> (String, String) {
        if self.oauth() {
            (self.email.clone(), self.access_token.clone())
        } else {
            (self.email.clone(), self.password.clone())
        }
    }
}
static SESSIONS: LazyLock<Mutex<HashMap<String, Account>>> = LazyLock::new(Default::default);
pub fn session(email: &str) -> Option<Account> {
    SESSIONS.lock().ok()?.get(email).cloned()
}
pub fn remember_session(account: Account) {
    if let Ok(mut sessions) = SESSIONS.lock() {
        sessions.insert(account.email.clone(), account);
    }
}
pub fn forget_session(email: &str) {
    if let Ok(mut sessions) = SESSIONS.lock() {
        sessions.remove(email);
    }
}
pub fn connected_accounts() -> Vec<String> {
    SESSIONS
        .lock()
        .map(|sessions| sessions.keys().cloned().collect())
        .unwrap_or_default()
}
impl Account {
    fn verify(&mut self) -> anyhow::Result<()> {
        use lettre::transport::smtp::authentication::Credentials;
        crate::account::ensure_fresh(self)?;
        let mut inbox = match crate::imap::login_account(self) {
            Ok(inbox) => inbox,
            Err(_) if !self.oauth()
                && self.imap == "imap.mail.me.com"
                && self.imap_user != self.email =>
            {
                self.imap_user = self.email.clone();
                crate::imap::login_account(self)?
            }
            Err(e) => return Err(e),
        };
        inbox.examine("INBOX")?;
        let _ = inbox.logout();
        let relay = if self.port == 465 {
            lettre::SmtpTransport::relay(&self.smtp)?
        } else {
            lettre::SmtpTransport::starttls_relay(&self.smtp)?
        };
        let (smtp_user, smtp_secret) = self.smtp_credential();
        let mut relay = relay
            .port(self.port)
            .credentials(Credentials::new(smtp_user, smtp_secret))
            .timeout(Some(Duration::from_secs(18)));
        if self.oauth() {
            relay = relay.authentication(vec![
                lettre::transport::smtp::authentication::Mechanism::Xoauth2,
            ]);
        }
        let smtp = relay.build();
        anyhow::ensure!(smtp.test_connection()?, "No se pudo validar SMTP");
        Ok(())
    }
}
pub struct Setup {
    pub email: String,
    password: String,
    imap: String,
    smtp: String,
    port587: bool,
    local: bool,
    offline: bool,
    details: bool,
    error: String,
    waiting: Option<mpsc::Receiver<Result<Account, String>>>,
    provider: Option<Provider>,
    cancel: Arc<AtomicBool>,
    started: Option<f64>,
    oauth: bool,
    oauth_client_id: String,
    oauth_auth_url: String,
    oauth_token_url: String,
    oauth_scopes: String,
    oauth_redirect: String,
    remember: bool,
    loaded_for: String,
}
impl Default for Setup {
    fn default() -> Self {
        Self {
            email: String::new(),
            password: String::new(),
            imap: String::new(),
            smtp: String::new(),
            port587: false,
            local: false,
            offline: false,
            details: false,
            error: String::new(),
            waiting: None,
            provider: None,
            cancel: Arc::new(AtomicBool::new(false)),
            started: None,
            oauth: false,
            oauth_client_id: String::new(),
            oauth_auth_url: String::new(),
            oauth_token_url: String::new(),
            oauth_scopes: String::new(),
            oauth_redirect: String::new(),
            remember: true,
            loaded_for: String::new(),
        }
    }
}
fn field(ui: &mut egui::Ui, label: &str, value: &mut String, password: bool) -> bool {
    ui.label(RichText::new(label).size(14.).color(look::ink()));
    let reply = ui.add(
        egui::TextEdit::singleline(value)
            .password(password)
            .background_color(look::bg())
            .hint_text(if password {
                "••••••••"
            } else if label == "Dirección de correo" {
                "tu@correo.com"
            } else if label == "Nombre del buzón" {
                "Nombre de usuario"
            } else {
                ""
            })
            .char_limit(2048)
            .desired_width(ui.available_width() - 22.)
            .margin(egui::Margin::symmetric(10, 9)),
    );
    reply.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}
impl Setup {
    fn prefill(&mut self, db: &Connection) {
        let email = self.email.trim().to_ascii_lowercase();
        if email.is_empty() || self.loaded_for == email {
            return;
        }
        self.loaded_for = email.clone();
        if let Ok(Some(account)) = crate::account::load_config(db, &email) {
            self.oauth = account.oauth();
            self.imap = account.imap;
            self.smtp = account.smtp;
            self.port587 = account.port == 587;
            self.oauth_client_id = account.oauth_client_id;
            self.oauth_auth_url = account.oauth_auth_url;
            self.oauth_token_url = account.oauth_token_url;
            self.oauth_scopes = account.oauth_scopes;
            self.oauth_redirect = account.oauth_redirect;
            self.remember = account.remember;
            if let Some(provider) = crate::provider::OPTIONS
                .iter()
                .find(|provider| provider.name() == account.provider)
            {
                self.provider = Some(*provider);
            }
        }
    }
    fn apply_oauth_preset(&mut self, provider: Provider) {
        if let Some((auth, token, scopes)) = provider.oauth() {
            if self.oauth_auth_url.is_empty() {
                self.oauth_auth_url = auth.into();
            }
            if self.oauth_token_url.is_empty() {
                self.oauth_token_url = token.into();
            }
            if self.oauth_scopes.is_empty() {
                self.oauth_scopes = scopes.into();
            }
        }
        if provider == Provider::Microsoft {
            self.oauth = true;
            if self.oauth_redirect.is_empty() {
                self.oauth_redirect = "http://localhost".into();
            }
        }
    }
    fn save(&mut self, db: &Connection, address: &str) -> bool {
        match api(db, "/api/account", Some(json!({"me":address}))) {
            Ok(_) => true,
            Err(e) => {
                self.error = e.to_string();
                false
            }
        }
    }
    fn submit(&mut self, ctx: &egui::Context, db: &Connection) -> bool {
        self.error.clear();
        let Ok(addr) = mail::address(&self.email) else {
            self.error = "Revisa el formato de la dirección.".into();
            return false;
        };
        if self.local {
            if !addr.ends_with("@local") {
                self.error = "Escribe solo un nombre o usa la terminación @local.".into();
                return false;
            }
            return self.save(db, &addr);
        }
        if addr.ends_with("@local") {
            self.error = "Introduce una dirección completa o elige Buzón local.".into();
            return false;
        }
        if self.offline {
            return self.save(db, &addr);
        }
        let provider = self.provider.unwrap_or_else(|| Provider::detect(&addr));
        if !self.details {
            self.provider = Some(provider);
            self.details = true;
            ctx.request_repaint();
            return false;
        }
        let (imap, smtp, port) = if provider == Provider::Manual {
            (
                self.imap.trim(),
                self.smtp.trim(),
                if self.port587 { 587 } else { 465 },
            )
        } else {
            provider.servers()
        };
        if imap.is_empty() || smtp.is_empty() {
            self.error = "Completa los servidores IMAP y SMTP.".into();
            return false;
        }
        if self.oauth {
            if self.oauth_client_id.trim().is_empty()
                || self.oauth_auth_url.trim().is_empty()
                || self.oauth_token_url.trim().is_empty()
                || self.oauth_scopes.trim().is_empty()
            {
                self.error = "Completa el Client ID y los datos OAuth.".into();
                return false;
            }
        } else if self.password.trim().is_empty() {
            self.error = "Introduce la contraseña de aplicación.".into();
            return false;
        }
        let mut account = Account {
            imap_user: if provider == Provider::Apple {
                addr.split('@').next().unwrap().into()
            } else {
                addr.clone()
            },
            email: addr,
            password: std::mem::take(&mut self.password),
            imap: imap.into(),
            smtp: smtp.into(),
            port,
            auth_kind: if self.oauth { "oauth" } else { "password" }.into(),
            oauth_client_id: self.oauth_client_id.trim().into(),
            oauth_auth_url: self.oauth_auth_url.trim().into(),
            oauth_token_url: self.oauth_token_url.trim().into(),
            oauth_scopes: self.oauth_scopes.trim().into(),
            oauth_redirect: self.oauth_redirect.trim().into(),
            remember: self.remember,
            provider: provider.name().into(),
            ..Default::default()
        };
        if matches!(provider, Provider::Gmail | Provider::Yahoo | Provider::Aol) {
            account.password.retain(|c| !c.is_whitespace());
        }
        let (tx, rx) = mpsc::channel();
        self.waiting = Some(rx);
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<Account, String> {
                if cancel.load(Ordering::Acquire) {
                    return Err("Cancelado".into());
                }
                if account.oauth() {
                    crate::account::authorize(&mut account)
                        .map_err(|error| error.to_string())?;
                }
                account.verify().map_err(|error| {
                    format!("No se pudo validar la conexión IMAP y SMTP: {error}")
                })?;
                Ok(account)
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        false
    }
    pub fn show(&mut self, ctx: &egui::Context, db: &Connection, can_cancel: bool) -> Option<bool> {
        if let Some(rx) = &self.waiting {
            match rx.try_recv() {
                Ok(Ok(account)) => {
                    self.waiting = None;
                    if self.save(db, &account.email) {
                        if let Err(error) = crate::account::save_config(db, &account) {
                            self.error = error.to_string();
                        } else if account.remember {
                            if let Err(error) = crate::account::save_secret(&account) {
                                self.error = format!(
                                    "La cuenta funciona, pero no se pudo guardar en el llavero del sistema: {error}"
                                );
                            }
                        } else {
                            let _ = crate::account::delete_secret(&account.email);
                        }
                        remember_session(account);
                        return Some(true);
                    }
                }
                Ok(Err(message)) => {
                    self.waiting = None;
                    self.error = message;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                _ => {
                    self.waiting = None;
                    self.error="No se pudo conectar. Revisa los servidores, la red y las credenciales.".into();
                }
            }
        }
        self.prefill(db);
        let mut result = None;
        let now = ctx.input(|i| i.time);
        let p = crate::motion(ctx, *self.started.get_or_insert(now), 0.48);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(look::bg())).show(ctx,|ui|{
        let bounds=ui.max_rect();
        let center=bounds.center();
        for (off,r,color) in [(vec2(-260.,-125.),150.,look::choose(C::from_rgb(226,235,255),C::from_rgb(25,42,76))),(vec2(260.,159.),112.,look::choose(C::from_rgb(218,244,242),C::from_rgb(16,54,64)))]{
            ui.painter().circle_filled(center+off*p,r,color);
        }
        let auto=Provider::detect(&self.email);
        let tall=self.details;
        egui::ScrollArea::vertical().show(ui,|ui|{
         ui.add_space(((bounds.height()-if tall{622.}else if !self.details{410.}else{450.})*0.5).max(10.)+22.*(1.-p));
         ui.vertical_centered(|ui|{
          egui::Frame::new().fill(look::panel()).corner_radius(22).inner_margin(30).show(ui,|ui|{
            ui.set_width(424.);
            ui.set_opacity(0.25+0.75*p);
            look::logo(ui,58.+6.*p);
            ui.heading(if can_cancel{"Añadir o conectar correo"}else{"Te damos la bienvenida a Brisa"});
            ui.label(RichText::new("Elige cómo quieres usar el correo en este equipo.").color(look::muted()));
            ui.add_space(6.);
            if self.waiting.is_some(){
                ui.spinner();ui.label("Autorizando y comprobando IMAP y SMTP…");
                if ui.button("Cancelar").clicked(){self.cancel.store(true,Ordering::Release);self.waiting=None;}
                return;
            }
            ui.with_layout(egui::Layout::top_down(egui::Align::Min),|ui|{
                let enter;
                if !self.details{
                ui.horizontal(|ui|{
                    for (local,title) in [(false,"Correo electrónico"),(true,"Buzón local")]{
                        let active=local==self.local;
                        if ui.add_sized([207.,34.],egui::Button::new(RichText::new(title).color(if active{look::accent()}else{look::ink()})).corner_radius(10).fill(if active{look::soft()}else{look::bg()})).clicked()&&!active{
                            self.local=local; self.error.clear();self.email.clear();self.password.clear();
                        }
                    }
                });
                enter=field(ui,if self.local{"Nombre del buzón"}else{"Dirección de correo"},&mut self.email,false);
                if self.local{
                    ui.label("Se añadirá @local al nombre. Funciona sin Internet entre buzones de este equipo.");
                }else{
                    if self.email.contains('@'){
                        let detected=Provider::detect(&self.email);
                        ui.colored_label(look::accent(),if detected==Provider::Manual{"Dominio propio · elige el proveedor al continuar".into()}else{format!("Proveedor detectado · {}",detected.name())});
                    }
                    ui.checkbox(&mut self.offline,"Usar sin conexión por ahora");
                    if self.offline{
                        ui.label("Solo se guardará la dirección. Podrás conectar el correo más adelante.");
                    }
                }
                }else{
                    ui.horizontal_wrapped(|ui|{
                        ui.strong(&self.email);
                        if ui.button("Cambiar").clicked(){self.details=false;self.provider=None;self.password.clear();self.imap.clear();self.smtp.clear();self.error.clear();}
                    });
                    let mut selected=self.provider.unwrap_or(auto);
                    egui::ComboBox::from_id_salt("proveedor").width(275.).selected_text(selected.name()).show_ui(ui,|ui|{
                        for p in crate::provider::OPTIONS{ui.selectable_value(&mut selected,p,p.name());}
                    });
                    if self.provider!=Some(selected){self.provider=Some(selected);self.password.clear();self.error.clear();self.apply_oauth_preset(selected);}
                    let (steps,link)=selected.help();
                    ui.label(steps);
                    if !link.is_empty(){ui.hyperlink_to("Abrir instrucciones o ajustes oficiales",link);}
                    if selected==Provider::Manual{
                        ui.columns(2,|cols|{
                            field(&mut cols[0],"Servidor IMAP · 993",&mut self.imap,false);
                            field(&mut cols[1],"Servidor SMTP",&mut self.smtp,false);
                        });
                        ui.horizontal(|ui|{ui.label("Puerto SMTP");ui.radio_value(&mut self.port587,false,"465 · TLS");ui.radio_value(&mut self.port587,true,"587 · STARTTLS");});
                    }else{
                        let (i,s,p)=selected.servers();
                        ui.label(RichText::new(format!("{i} · 993   /   {s} · {p}")).size(13.).color(look::muted()));
                    }
                    ui.horizontal(|ui|{
                        ui.radio_value(&mut self.oauth,false,"Contraseña de aplicación");
                        ui.radio_value(&mut self.oauth,true,"OAuth 2.0");
                    });
                    if self.oauth{
                        self.apply_oauth_preset(selected);
                        enter=field(ui,"Client ID público de OAuth",&mut self.oauth_client_id,false);
                        field(ui,"URL de autorización",&mut self.oauth_auth_url,false);
                        field(ui,"URL de token",&mut self.oauth_token_url,false);
                        field(ui,"Permisos (scopes)",&mut self.oauth_scopes,false);
                        field(ui,"Retorno local (opcional)",&mut self.oauth_redirect,false);
                        ui.label(RichText::new("Se abrirá el navegador. Brisa usa Authorization Code + PKCE y no necesita secreto de cliente.").size(13.).color(look::muted()));
                    }else{
                        enter=field(ui,"Contraseña de aplicación",&mut self.password,true);
                    }
                    ui.checkbox(&mut self.remember,"Recordar la sesión en el llavero del sistema");
                    ui.label(RichText::new(if self.remember{
                        "La contraseña o el token se guardarán en Windows Credential Manager o Secret Service, nunca en la base de Brisa."
                    }else{
                        "Las credenciales solo se conservarán durante esta sesión."
                    }).size(13.).color(look::muted()));
                }
                if !self.error.is_empty(){ui.colored_label(look::text(C::from_rgb(185,42,60)),&self.error);}
                ui.add_space(3.);
                let label=if self.local{"Crear buzón"}else if self.offline{"Añadir dirección"}else if self.details{"Conectar cuenta"}else{"Continuar"};
                if ui.add_sized([424.,40.],egui::Button::new(RichText::new(label).color(C::WHITE).size(16.)).fill(BLUE).corner_radius(10)).clicked()||enter{
                    if self.submit(ctx,db){result=Some(true);}
                }
            });
            if can_cancel&&ui.button("Volver").clicked(){result=Some(false);}
          });
         });
         ui.add_space(16.);
        });
    });
        result
    }
}

#[test]
fn primera_configuracion() -> anyhow::Result<()> {
    let db = Connection::open_in_memory()?;
    mail::init(&db)?;
    let ctx = egui::Context::default();
    let mut setup = Setup::default();
    for invalid in ["", "invalido", "a@", "invalido @example.com"] {
        setup.email = invalid.into();
        assert!(!setup.submit(&ctx, &db));
    }
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM active_profile", [], |r| r
            .get::<_, usize>(0))?,
        0
    );
    setup.email = "cuenta@example.org".into();
    assert!(!setup.submit(&ctx, &db));
    assert!(setup.details);
    setup.offline = true;
    assert!(setup.submit(&ctx, &db));
    mail::init(&db)?;
    let data = api(&db, "/api/mail", None)?;
    assert_eq!(data["accounts"], json!(["cuenta@example.org"]));
    assert_eq!(data["messages"], json!([]));
    Ok(())
}
