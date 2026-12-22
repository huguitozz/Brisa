//! Buzones locales para una instalación de un solo usuario.
//! La aplicación gestiona la transacción completa de cada escritura.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use lettre::{
    Message, SmtpTransport, Transport,
    message::{Attachment, MultiPart, SinglePart},
    transport::smtp::authentication::Credentials,
};
use mailparse::{DispositionType, MailHeaderMap, ParsedMail};
use regex::Regex;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};

type File = (String, Vec<u8>, String);
const LIMIT: usize = 25 * 1024 * 1024;
const LOCAL: &str = r"^[a-z0-9][a-z0-9._+-]{0,62}@local$";
const EXTERNAL: &str = r"^[a-zA-Z0-9_.+%-]+@(?:[a-zA-Z0-9-]+\.)+[a-zA-Z]{2,63}$";

#[derive(Default)]
struct Mail<'a> {
    sender: &'a str,
    sender_name: &'a str,
    to: &'a str,
    cc: &'a str,
    bcc: &'a str,
    reply_to: &'a str,
    subject: &'a str,
    body: &'a str,
    html: Option<&'a str>,
    files: &'a [File],
    message_id: &'a str,
    in_reply_to: &'a str,
    refs: &'a str,
    auth_results: &'a str,
    list_unsubscribe: &'a str,
}
impl Mail<'_> {
    fn save(
        &self,
        db: &Connection,
        owner: &str,
        folder: &str,
        date: DateTime<Utc>,
        starred: bool,
        unread: bool,
        label: &str,
    ) -> Result<i64> {
        db.execute("INSERT OR IGNORE INTO profiles(email) VALUES(?)", [owner])?;
        db.execute(
            r#"INSERT INTO messages(owner,sender,"to",cc,bcc,reply_to,subject,body,folder,date,
               starred,unread,label,message_id,in_reply_to,refs,thread_key,auth_results,list_unsubscribe)
               VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"#,
            params![
                owner,
                self.sender,
                self.to,
                self.cc,
                self.bcc,
                self.reply_to,
                self.subject,
                self.body,
                folder,
                date.to_rfc3339(),
                starred,
                unread,
                label,
                self.message_id,
                self.in_reply_to,
                self.refs,
                thread_key(self.subject, self.message_id, self.in_reply_to, self.refs),
                self.auth_results,
                self.list_unsubscribe,
            ],
        )?;
        let mid = db.last_insert_rowid();
        for (name, data, mime) in self.files {
            db.execute(
                "INSERT INTO attachments(mid,name,data,mime) VALUES(?,?,?,?)",
                params![mid, name, data, mime],
            )?;
        }
        if !label.is_empty() {
            db.execute(
                "INSERT OR IGNORE INTO message_labels(mid,label) VALUES(?,?)",
                params![mid, label],
            )?;
        }
        harvest_contacts(db, owner, &[self.sender, self.to, self.cc]);
        Ok(mid)
    }

    fn build(&self, to: &BTreeSet<String>, cc: &BTreeSet<String>, bcc: &BTreeSet<String>) -> Result<Message> {
        let account = crate::setup::session(self.sender);
        let sender = if account.is_some() {
            self.sender.to_owned()
        } else {
            sender()
        };
        ensure!(
            Regex::new(EXTERNAL)?.is_match(&sender),
            "Comprueba la dirección del remitente."
        );
        let display = self.sender_name.trim();
        let from: lettre::message::Mailbox = if display.is_empty() {
            sender.parse()?
        } else {
            format!("{display} <{sender}>").parse()?
        };
        let mut builder = Message::builder()
            .from(from)
            .subject(self.subject)
            .date_now();
        if !self.message_id.is_empty() {
            builder = builder.message_id(Some(self.message_id.to_owned()));
        }
        if !self.reply_to.is_empty() {
            if let Ok(mailbox) = self.reply_to.parse() {
                builder = builder.reply_to(mailbox);
            }
        }
        if !self.in_reply_to.is_empty() {
            builder = builder.in_reply_to(self.in_reply_to.to_owned());
        }
        if !self.refs.is_empty() {
            builder = builder.references(self.refs.to_owned());
        }
        for address in to {
            builder = builder.to(address.parse()?);
        }
        for address in cc {
            builder = builder.cc(address.parse()?);
        }
        for address in bcc {
            builder = builder.bcc(address.parse()?);
        }
        let body_part = match self.html {
            Some(html) if !html.trim().is_empty() => {
                MultiPart::alternative_plain_html(self.body.to_string(), html.to_string())
            }
            _ => MultiPart::alternative().singlepart(SinglePart::plain(self.body.to_string())),
        };
        let mut multipart = MultiPart::mixed().multipart(body_part);
        for (name, data, mime) in self.files {
            let content_type = if mime.is_empty() {
                "application/octet-stream"
            } else {
                mime.as_str()
            };
            multipart = multipart.singlepart(
                Attachment::new(name.replace(['\n', '\r'], ""))
                    .body(data.clone(), content_type.parse().unwrap_or_else(|_| {
                        "application/octet-stream".parse().unwrap()
                    })),
            );
        }
        Ok(builder.multipart(multipart)?)
    }

    fn smtp(
        &self,
        to: &BTreeSet<String>,
        cc: &BTreeSet<String>,
        bcc: &BTreeSet<String>,
    ) -> Result<Vec<u8>> {
        let mut account = crate::setup::session(self.sender);
        if let Some(account) = account.as_mut() {
            crate::account::ensure_fresh(account)?;
        }
        let host = account
            .as_ref()
            .map(|c| c.smtp.clone())
            .unwrap_or_else(|| env("SMTP_HOST"));
        let sender = if account.is_some() {
            self.sender.to_owned()
        } else {
            sender()
        };
        ensure!(
            self.sender.ends_with("@local") || sender.eq_ignore_ascii_case(self.sender),
            "Conecta esta cuenta antes de enviar correo externo."
        );
        ensure!(
            !host.is_empty() && !sender.is_empty(),
            "Para enviar fuera de @local, conecta una cuenta SMTP."
        );
        let message = self.build(to, cc, bcc)?;
        let raw = message.formatted();
        let port = if let Some(c) = &account {
            c.port
        } else {
            std::env::var("SMTP_PORT")
                .unwrap_or_else(|_| "465".into())
                .parse::<u16>()
                .context("Revisa SMTP_PORT.")?
        };
        let mut transport = if port == 465 {
            SmtpTransport::relay(&host)?
        } else {
            SmtpTransport::starttls_relay(&host)?
        };
        let user = env("SMTP_USER");
        if let Some(c) = account {
            let (smtp_user, secret) = c.smtp_credential();
            transport = transport.credentials(Credentials::new(smtp_user, secret));
            if c.oauth() {
                transport = transport.authentication(vec![
                    lettre::transport::smtp::authentication::Mechanism::Xoauth2,
                ]);
            }
        } else if !user.is_empty() {
            transport = transport.credentials(Credentials::new(user, env("SMTP_PASSWORD")));
        }
        transport
            .port(port)
            .timeout(Some(std::time::Duration::from_secs(25)))
            .build()
            .send(&message)
            .context("Error SMTP. Comprueba los ajustes y la entrega antes de reintentar.")?;
        Ok(raw)
    }
}


pub fn normalized_subject(subject: &str) -> String {
    let mut value = subject.trim().to_lowercase();
    loop {
        let trimmed = value.trim_start().to_owned();
        let mut changed = false;
        for prefix in ["re:", "fw:", "fwd:", "rv:", "aw:", "wg:"] {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                value = rest.trim().to_owned();
                changed = true;
                break;
            }
        }
        if let Some(rest) = trimmed
            .strip_prefix('[')
            .and_then(|v| v.split_once(']').map(|(_, rest)| rest.trim().to_owned()))
        {
            value = rest;
            changed = true;
        }
        if !changed {
            value = trimmed;
            break;
        }
    }
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn thread_key(subject: &str, message_id: &str, in_reply_to: &str, refs: &str) -> String {
    let root = refs
        .split_whitespace()
        .next()
        .filter(|v| !v.is_empty())
        .or_else(|| (!in_reply_to.is_empty()).then_some(in_reply_to))
        .or_else(|| (!message_id.is_empty()).then_some(message_id));
    match root {
        Some(root) => format!("id:{}", root.trim().trim_matches(['<', '>']).to_lowercase()),
        None => format!("subject:{}", normalized_subject(subject)),
    }
}

pub fn addresses(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Ok(parsed) = mailparse::addrparse(raw) {
        for item in parsed.into_inner() {
            match item {
                mailparse::MailAddr::Single(single) => out.push((
                    single.display_name.unwrap_or_default(),
                    single.addr.to_ascii_lowercase(),
                )),
                mailparse::MailAddr::Group(group) => {
                    for single in group.addrs {
                        out.push((
                            single.display_name.unwrap_or_default(),
                            single.addr.to_ascii_lowercase(),
                        ));
                    }
                }
            }
        }
    }
    if out.is_empty() {
        for part in raw.split([',', ';']).map(str::trim).filter(|s| s.contains('@')) {
            out.push((String::new(), part.trim_matches(['<', '>']).to_ascii_lowercase()));
        }
    }
    out
}

fn harvest_contacts(db: &Connection, owner: &str, fields: &[&str]) {
    if owner.is_empty() {
        return;
    }
    for field in fields {
        for (name, email) in addresses(field) {
            if email == owner || !email.contains('@') {
                continue;
            }
            let _ = db.execute(
                r#"INSERT INTO contacts(owner,email,name,uses,last_used) VALUES(?,?,?,1,?)
                   ON CONFLICT(owner,email) DO UPDATE SET
                   name=CASE WHEN excluded.name<>'' THEN excluded.name ELSE contacts.name END,
                   uses=contacts.uses+1,last_used=excluded.last_used"#,
                params![owner, email, name, Utc::now().to_rfc3339()],
            );
        }
    }
}

fn env(key: &str) -> String {
    std::env::var(key).unwrap_or_default()
}
fn sender() -> String {
    let s = env("SMTP_FROM");
    if s.is_empty() { env("SMTP_USER") } else { s }
}

fn add_column(db: &Connection, table: &str, column: &str, kind: &str) -> Result<()> {
    let mut stmt = db.prepare(&format!("PRAGMA table_info({table})"))?;
    let columns = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !columns.iter().any(|c| c == column) {
        db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"))?;
    }
    Ok(())
}

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(r#"
    CREATE TABLE IF NOT EXISTS profiles(email TEXT PRIMARY KEY);
    CREATE TABLE IF NOT EXISTS active_profile(id INTEGER PRIMARY KEY, me TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS messages(
        id INTEGER PRIMARY KEY AUTOINCREMENT, owner TEXT, sender TEXT, "to" TEXT,
        subject TEXT, body TEXT, date TEXT, folder TEXT, starred INTEGER, unread INTEGER, label TEXT);
    CREATE INDEX IF NOT EXISTS owner_date ON messages(owner,date DESC);
    CREATE TABLE IF NOT EXISTS attachments(
        id INTEGER PRIMARY KEY AUTOINCREMENT, mid INTEGER, name TEXT, data BLOB);
    CREATE TABLE IF NOT EXISTS mail_mime(mid INTEGER PRIMARY KEY, html TEXT, source TEXT, uid INTEGER, UNIQUE(source,uid));
    CREATE TRIGGER IF NOT EXISTS tidy_mime AFTER DELETE ON messages BEGIN
        DELETE FROM mail_mime WHERE mid=old.id;
    END;
    CREATE INDEX IF NOT EXISTS attachment_mid ON attachments(mid);
    CREATE TRIGGER IF NOT EXISTS tidy AFTER DELETE ON messages BEGIN
        DELETE FROM attachments WHERE mid=old.id;
    END;
    "#)?;
    // Migraciones aditivas: las bases 1.5 siguen abriendo sin perder datos.
    for (table, column, kind) in [
        ("profiles", "display_name", "TEXT DEFAULT ''"),
        ("profiles", "signature", "TEXT DEFAULT ''"),
        ("profiles", "reply_to", "TEXT DEFAULT ''"),
        ("profiles", "provider", "TEXT DEFAULT ''"),
        ("profiles", "imap_host", "TEXT DEFAULT ''"),
        ("profiles", "smtp_host", "TEXT DEFAULT ''"),
        ("profiles", "smtp_port", "INTEGER DEFAULT 465"),
        ("profiles", "imap_user", "TEXT DEFAULT ''"),
        ("profiles", "auth_kind", "TEXT DEFAULT 'password'"),
        ("profiles", "oauth_client_id", "TEXT DEFAULT ''"),
        ("profiles", "oauth_auth_url", "TEXT DEFAULT ''"),
        ("profiles", "oauth_token_url", "TEXT DEFAULT ''"),
        ("profiles", "oauth_scopes", "TEXT DEFAULT ''"),
        ("profiles", "oauth_redirect", "TEXT DEFAULT ''"),
        ("profiles", "remember_secret", "INTEGER DEFAULT 0"),
        ("messages", "cc", "TEXT DEFAULT ''"),
        ("messages", "bcc", "TEXT DEFAULT ''"),
        ("messages", "reply_to", "TEXT DEFAULT ''"),
        ("messages", "message_id", "TEXT DEFAULT ''"),
        ("messages", "in_reply_to", "TEXT DEFAULT ''"),
        ("messages", "refs", "TEXT DEFAULT ''"),
        ("messages", "thread_key", "TEXT DEFAULT ''"),
        ("messages", "remote_folder", "TEXT DEFAULT ''"),
        ("messages", "remote_uid", "INTEGER"),
        ("messages", "remote_uidvalidity", "INTEGER"),
        ("messages", "remote_flags", "TEXT DEFAULT ''"),
        ("messages", "answered", "INTEGER DEFAULT 0"),
        ("messages", "snoozed_until", "TEXT DEFAULT ''"),
        ("messages", "reminder_at", "TEXT DEFAULT ''"),
        ("messages", "reminder_done", "INTEGER DEFAULT 0"),
        ("messages", "scheduled_at", "TEXT DEFAULT ''"),
        ("messages", "send_state", "TEXT DEFAULT ''"),
        ("messages", "send_attempts", "INTEGER DEFAULT 0"),
        ("messages", "auth_results", "TEXT DEFAULT ''"),
        ("messages", "list_unsubscribe", "TEXT DEFAULT ''"),
        ("attachments", "mime", "TEXT DEFAULT ''"),
        ("mail_mime", "raw", "BLOB"),
    ] {
        add_column(db, table, column, kind)?;
    }
    db.execute_batch(r#"
    CREATE TABLE IF NOT EXISTS mail_folders(
        owner TEXT, remote_name TEXT, local_folder TEXT, delimiter TEXT,
        attributes TEXT DEFAULT '', uidvalidity INTEGER, uidnext INTEGER,
        highest_uid INTEGER DEFAULT 0, partial INTEGER DEFAULT 0,
        last_sync TEXT DEFAULT '', PRIMARY KEY(owner,remote_name));
    CREATE TABLE IF NOT EXISTS mail_outbox(
        id INTEGER PRIMARY KEY AUTOINCREMENT, owner TEXT, message_id INTEGER,
        action TEXT, payload TEXT DEFAULT '{}', state TEXT DEFAULT 'pending',
        attempts INTEGER DEFAULT 0, next_try TEXT DEFAULT '',
        last_error TEXT DEFAULT '', created TEXT, updated TEXT);
    CREATE INDEX IF NOT EXISTS outbox_message_state ON mail_outbox(message_id,state);
    CREATE INDEX IF NOT EXISTS mail_outbox_due ON mail_outbox(owner,state,next_try,id);
    CREATE TABLE IF NOT EXISTS mail_rules(
        id INTEGER PRIMARY KEY AUTOINCREMENT, owner TEXT, name TEXT,
        enabled INTEGER DEFAULT 1, priority INTEGER DEFAULT 100,
        field TEXT DEFAULT 'from', operator TEXT DEFAULT 'contains',
        pattern TEXT DEFAULT '', action TEXT DEFAULT 'label',
        action_value TEXT DEFAULT '', stop INTEGER DEFAULT 0);
    CREATE TABLE IF NOT EXISTS contacts(
        owner TEXT, email TEXT, name TEXT DEFAULT '', uses INTEGER DEFAULT 0,
        last_used TEXT DEFAULT '', favorite INTEGER DEFAULT 0,
        PRIMARY KEY(owner,email));
    CREATE TABLE IF NOT EXISTS mail_templates(
        id INTEGER PRIMARY KEY AUTOINCREMENT, owner TEXT, name TEXT,
        subject TEXT DEFAULT '', body TEXT DEFAULT '');
    CREATE TABLE IF NOT EXISTS trusted_senders(
        owner TEXT, sender TEXT, load_images INTEGER DEFAULT 1,
        PRIMARY KEY(owner,sender));
    CREATE TABLE IF NOT EXISTS mail_settings(
        owner TEXT, key TEXT, value TEXT, PRIMARY KEY(owner,key));
    CREATE TABLE IF NOT EXISTS message_labels(
        mid INTEGER, label TEXT, PRIMARY KEY(mid,label));
    CREATE TABLE IF NOT EXISTS saved_searches(
        id INTEGER PRIMARY KEY AUTOINCREMENT, owner TEXT, name TEXT, query TEXT);
    CREATE INDEX IF NOT EXISTS messages_thread ON messages(owner,thread_key,date);
    CREATE INDEX IF NOT EXISTS messages_remote ON messages(owner,remote_folder,remote_uidvalidity,remote_uid);
    CREATE INDEX IF NOT EXISTS messages_message_id ON messages(owner,message_id);
    CREATE INDEX IF NOT EXISTS messages_due ON messages(folder,scheduled_at,snoozed_until,reminder_at);
    "#)?;
    // Índice FTS5 para buzones grandes, mantenido por disparadores.
    let _ = db.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS mail_fts USING fts5(subject,sender,body,content='messages',content_rowid='id');
         CREATE TRIGGER IF NOT EXISTS mail_fts_insert AFTER INSERT ON messages BEGIN
           INSERT INTO mail_fts(rowid,subject,sender,body) VALUES(new.id,new.subject,new.sender,new.body);
         END;
         CREATE TRIGGER IF NOT EXISTS mail_fts_delete AFTER DELETE ON messages BEGIN
           INSERT INTO mail_fts(mail_fts,rowid,subject,sender,body) VALUES('delete',old.id,old.subject,old.sender,old.body);
         END;
         CREATE TRIGGER IF NOT EXISTS mail_fts_update AFTER UPDATE OF subject,sender,body ON messages BEGIN
           INSERT INTO mail_fts(mail_fts,rowid,subject,sender,body) VALUES('delete',old.id,old.subject,old.sender,old.body);
           INSERT INTO mail_fts(rowid,subject,sender,body) VALUES(new.id,new.subject,new.sender,new.body);
         END;
         CREATE TABLE IF NOT EXISTS brisa_flags(name TEXT PRIMARY KEY);",
    );
    // Una tabla FTS con contenido externo enumera también las filas no indexadas.
    // Reconstruir una sola vez para bases anteriores a la creación del índice.
    if db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='mail_fts') AND NOT EXISTS(SELECT 1 FROM brisa_flags WHERE name='mail_fts_rebuilt_167')",[],|r|r.get::<_,bool>(0))? {
        db.execute("INSERT INTO mail_fts(mail_fts) VALUES('rebuild')",[])?;
        db.execute("INSERT OR IGNORE INTO brisa_flags(name) VALUES('mail_fts_rebuilt_167')",[])?;
    }
    // Las descargas 1.5 guardaban origen y UID en mail_mime. Se convierten
    // en correspondencia remota para no duplicar INBOX al sincronizar carpetas.
    {
        let mut stmt = db.prepare(
            "SELECT mid,source,uid FROM mail_mime WHERE uid IS NOT NULL AND source LIKE '[%'",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        for (mid, source, uid) in rows {
            let validity = source
                .trim_end_matches(']')
                .rsplit(',')
                .next()
                .and_then(|v| v.trim().parse::<i64>().ok());
            db.execute(
                "UPDATE messages SET remote_folder='INBOX',remote_uid=?,remote_uidvalidity=? WHERE id=? AND remote_uid IS NULL",
                params![uid, validity, mid],
            )?;
        }
    }
    db.execute(
        "UPDATE messages SET thread_key=lower(trim(replace(replace(replace(subject,'Re:',''),'Fwd:',''),'FW:',''))) WHERE thread_key=''",
        [],
    )?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS legacy_demo(mid INTEGER PRIMARY KEY);
    CREATE TABLE IF NOT EXISTS brisa_flags(name TEXT PRIMARY KEY);",
    )?;
    if db.execute(
        "INSERT OR IGNORE INTO brisa_flags VALUES('blank_start')",
        [],
    )? == 1
        && db.query_row(
            "SELECT count(*) FROM messages WHERE id BETWEEN 1 AND 9 AND owner='hugo@local'",
            [],
            |r| r.get::<_, usize>(0),
        )? == 9
    {
        hide_legacy(db)?;
    }
    Ok(())
}

// Reconocer la instalación anterior solo si coinciden los nueve mensajes.
// No se elimina ningún mensaje ni adjunto.
fn hide_legacy(db: &Connection) -> Result<()> {
    let samples = [
        (
            "alex",
            "¿Quedamos para terminar la presentación?",
            "Tengo listas las fotos del montaje. ¿Te va bien a las cinco para repasar las diapositivas y preparar la exposición?",
            "Estudios",
        ),
        (
            "nora",
            "Bocetos para la nueva web",
            "Te paso la paleta que comentamos. Me gusta el azul para los botones y el fondo claro para las tarjetas.",
            "Proyectos",
        ),
        (
            "biblioteca",
            "Reserva disponible",
            "Ya puedes pasar a recoger tu ejemplar de La Odisea. Te lo guardamos hasta el viernes.",
            "",
        ),
        (
            "marc",
            "Ruta en bici del sábado",
            "Salimos a las nueve desde la estación. He pensado en una ruta de unos 24 km por el río. ¿Te apuntas?",
            "Personal",
        ),
        (
            "laia",
            "Apuntes de matemáticas",
            "He añadido los ejercicios de logaritmos al final del resumen. Si quieres, mañana los repasamos juntos.",
            "Estudios",
        ),
        (
            "alex",
            "Pruebas del servidor local",
            "El servidor ya arranca solo después de reiniciar. Nos queda probar la restauración de la copia de seguridad.",
            "Proyectos",
        ),
        (
            "club",
            "Cambio de pista para el entrenamiento",
            "Esta semana jugamos en la pista 3 del pabellón. Mantenemos el horario habitual de las seis.",
            "",
        ),
        (
            "pau",
            "Lista de música para el viaje",
            "He añadido las canciones que me recomendaste. ¿Qué más ponemos para la vuelta?",
            "Personal",
        ),
        (
            "equipo",
            "Tu primer correo local",
            "Estos mensajes son ejemplos. Prueba a escribir a alex@local y cambia de buzón para recibirlo. También puedes importar tu correo desde archivos EML o MBOX.",
            "",
        ),
    ];
    for (i, (user, subject, body, _)) in samples.iter().enumerate() {
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE id=? AND owner='hugo@local' AND sender=? AND subject=? AND body=?)",
         params![i+1,format!("{user}@local"),subject,body],|r|r.get::<_,bool>(0))? { return Ok(()) }
    }
    db.execute(
        "INSERT OR IGNORE INTO legacy_demo SELECT id FROM messages WHERE id BETWEEN 1 AND 9",
        [],
    )?;
    db.execute("DELETE FROM profiles WHERE email IN ('hugo@local','alex@local') AND NOT EXISTS(SELECT 1 FROM messages WHERE owner=email AND id NOT IN (SELECT mid FROM legacy_demo))",[])?;
    db.execute(
        "DELETE FROM active_profile WHERE me NOT IN (SELECT email FROM profiles)",
        [],
    )?;
    Ok(())
}

fn field<'a>(obj: &'a Value, key: &str, limit: usize) -> Result<&'a str> {
    let Some(value) = obj.get(key) else {
        return Ok("");
    };
    let s = value.as_str().context("Texto no válido.")?;
    ensure!(
        !s.contains('\0') && s.chars().count() <= limit,
        "Campo no válido o demasiado largo: {key}"
    );
    Ok(s)
}
fn decode(obj: &Value, limit: usize) -> Result<Vec<u8>> {
    let data = STANDARD
        .decode(obj["data"].as_str().context("Falta el archivo.")?)
        .context("Archivo dañado.")?;
    ensure!(
        data.len() <= limit,
        "El archivo supera el límite de {} MB.",
        limit / 1048576
    );
    Ok(data)
}
fn attachment(db: &Connection, me: &str, id: i64) -> Result<File> {
    db.query_row(
        "SELECT a.name,a.data,coalesce(a.mime,'') FROM attachments a JOIN messages m ON m.id=a.mid WHERE m.owner=? AND a.id=?",
        params![me, id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .context("No se encuentra el adjunto.")
}
fn attachment_any(db: &Connection, id: i64) -> Result<(String, File)> {
    db.query_row(
        "SELECT m.owner,a.name,a.data,coalesce(a.mime,'') FROM attachments a JOIN messages m ON m.id=a.mid WHERE a.id=?",
        [id],
        |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?))),
    )
    .context("No se encuentra el adjunto.")
}

const MAX_HTML: usize = 5 * 1024 * 1024;
#[derive(Default)]
struct Inline {
    data: HashMap<String, String>,
    bytes: usize,
}
impl Inline {
    fn add(&mut self, part: &ParsedMail<'_>) {
        let kind = part.ctype.mimetype.as_str();
        if self.data.len() >= 32
            || self.bytes >= MAX_HTML
            || !matches!(kind, "image/png" | "image/jpeg")
        {
            return;
        }
        let Some(id) = part.headers.get_first_value("Content-ID") else {
            return;
        };
        let id = id.trim().trim_matches(['<', '>']);
        if id.is_empty() || id.len() > 512 {
            return;
        }
        let Ok(raw) = part.get_body_raw() else { return };
        if raw.len() > 2 * 1024 * 1024
            || !(match kind {
                "image/png" => raw.starts_with(b"\x89PNG\r\n\x1a\n"),
                _ => raw.starts_with(b"\xff\xd8\xff"),
            })
        {
            return;
        }
        let url = format!("data:{kind};base64,{}", STANDARD.encode(raw));
        if self.bytes + url.len() <= MAX_HTML {
            self.bytes += url.len();
            self.data.insert(id.to_owned(), url);
        }
    }
    fn resolve(self, html: String) -> String {
        if self.data.is_empty() {
            return html;
        }
        let re = Regex::new(r#"(?i)\bsrc\s*=\s*["']?cid:([^"'\s<>]+)"#).unwrap();
        let mut out = String::new();
        let mut left = 0;
        let mut size = html.len();
        for c in re.captures_iter(&html).take(1000) {
            let id = c.get(1).unwrap();
            let Some(url) = self.data.get(id.as_str()) else {
                continue;
            };
            if size + url.len() > MAX_HTML {
                continue;
            }
            out.push_str(&html[left..id.start() - 4]);
            out.push_str(url);
            left = id.end();
            size += url.len();
        }
        out.push_str(&html[left..]);
        out
    }
}
fn collect_parts(
    msg: &ParsedMail<'_>,
    files: &mut Vec<File>,
    plain: &mut Option<String>,
    html: &mut Option<String>,
    inline: &mut Inline,
) -> Result<()> {
    inline.add(msg);
    let disp = msg.get_content_disposition();
    let name = disp
        .params
        .get("filename")
        .or_else(|| msg.ctype.params.get("name"));
    if name.is_some() || disp.disposition == DispositionType::Attachment {
        files.push((
            name.cloned().unwrap_or_else(|| "adjunto".into()),
            msg.get_body_raw()?,
            msg.ctype.mimetype.clone(),
        ));
    } else if !msg.subparts.is_empty() {
        for sub in &msg.subparts {
            collect_parts(sub, files, plain, html, inline)?;
        }
    } else {
        match msg.ctype.mimetype.as_str() {
            "text/plain" if plain.is_none() => *plain = Some(msg.get_body()?),
            "text/html" if html.is_none() => *html = Some(msg.get_body()?),
            _ => (),
        }
    }
    Ok(())
}
fn to_text(s: &str) -> Result<String> {
    let clean = Regex::new(r"(?is)<style\b.*?</style>|<script\b.*?</script>")?.replace_all(s, "");
    let multiline = Regex::new(r"(?i)<(?:br|/p|/div)\b[^>]*>")?.replace_all(&clean, "\n");
    let plain = Regex::new(r"<[^>]*>")?.replace_all(&multiline, "");
    Ok(html_escape::decode_html_entities(&plain).into_owned())
}

pub fn import_one(db: &Connection, me: &str, raw: &[u8]) -> Result<()> {
    let id = import_remote_message(db, me, raw, false, false, "Importado", "inbox", None, None, "")?;
    apply_rules(db, me, id)?;
    Ok(())
}

pub fn import_message(
    db: &Connection,
    me: &str,
    raw: &[u8],
    unread: bool,
    label: &str,
    origin: Option<(&str, u32)>,
) -> Result<()> {
    import_remote_message(db, me, raw, unread, false, label, "inbox", origin, None, "").map(|_| ())
}

/// Importa o actualiza una copia remota. La correspondencia es
/// carpeta + UIDVALIDITY + UID; si un mensaje movido localmente aún no tenía
/// UID en destino, se reconoce por Message-ID para no duplicarlo.
#[allow(clippy::too_many_arguments)]
pub fn import_remote_message(
    db: &Connection,
    me: &str,
    raw: &[u8],
    unread: bool,
    starred: bool,
    label: &str,
    folder: &str,
    origin: Option<(&str, u32)>,
    uidvalidity: Option<u32>,
    remote_flags: &str,
) -> Result<i64> {
    let msg = decode_message(me, raw)?;
    let scoped = origin.map(|(folder,_)| format!("imap:{}",json!([me,folder,uidvalidity])));
    let mime_origin = if uidvalidity.is_some() { scoped.as_deref().zip(origin.map(|o|o.1)) } else { origin };
    let remote_folder = origin.map(|o| o.0).unwrap_or_default();
    let remote_uid = origin.map(|o| i64::from(o.1));
    let existing: Option<i64> = if let (Some(uid), Some(validity)) = (remote_uid, uidvalidity) {
        db.query_row(
            "SELECT id FROM messages WHERE owner=? AND remote_folder=? AND remote_uid=? AND remote_uidvalidity=?",
            params![me, remote_folder, uid, validity],
            |r| r.get(0),
        )
        .ok()
    } else {
        None
    }
    .or_else(|| {
        (!msg.key.message_id.is_empty()).then(|| {
            db.query_row(
                "SELECT id FROM messages WHERE owner=? AND folder=? AND message_id=? AND remote_uid IS NULL ORDER BY id LIMIT 1",
                params![me, folder, msg.key.message_id],
                |r| r.get(0),
            )
            .ok()
        })?
    });
    // Antes de 1.5 no se conservaba el UID. Solo vincular una copia
    // inequívoca de la misma cuenta, con el mismo texto y cabeceras.
    let existing=existing.or_else(||{
        if uidvalidity.is_none() || folder!="inbox" {return None;}
        db.query_row(r#"SELECT min(id) FROM messages WHERE owner=? AND sender=? AND "to"=? AND subject=? AND date=? AND body=? AND remote_uid IS NULL AND folder='inbox' AND label!='Importado' AND NOT EXISTS(SELECT 1 FROM mail_mime WHERE mid=messages.id) HAVING count(*)=1"#,params![me,msg.key.sender,msg.key.to,msg.key.subject,msg.key.date.to_rfc3339(),msg.body],|r|r.get(0)).ok()
    });
    if let Some(mid) = existing {
        db.execute(
            r#"UPDATE messages SET folder=?,unread=?,starred=?,label=?,
               remote_folder=?,remote_uid=?,remote_uidvalidity=?,remote_flags=?,
               answered=CASE WHEN ? LIKE '%\\Answered%' THEN 1 ELSE answered END
               WHERE id=? AND owner=?"#,
            params![
                folder,
                unread,
                starred,
                label,
                remote_folder,
                remote_uid,
                uidvalidity,
                remote_flags,
                remote_flags,
                mid,
                me
            ],
        )?;
        save_mime(db, mid, msg.html, mime_origin, Some(raw))?;
        return Ok(mid);
    }
    let mid = Mail {
        sender: &msg.key.sender,
        to: &msg.key.to,
        cc: &msg.key.cc,
        bcc: &msg.key.bcc,
        reply_to: &msg.key.reply_to,
        subject: &msg.key.subject,
        body: &msg.body,
        html: msg.html.as_deref(),
        files: &msg.files,
        message_id: &msg.key.message_id,
        in_reply_to: &msg.key.in_reply_to,
        refs: &msg.key.refs,
        auth_results: &msg.key.auth_results,
        list_unsubscribe: &msg.key.list_unsubscribe,
        ..Default::default()
    }
    .save(db, me, folder, msg.key.date, starred, unread, label)?;
    db.execute(
        "UPDATE messages SET remote_folder=?,remote_uid=?,remote_uidvalidity=?,remote_flags=?,answered=? WHERE id=?",
        params![
            remote_folder,
            remote_uid,
            uidvalidity,
            remote_flags,
            remote_flags.contains("\\Answered"),
            mid
        ],
    )?;
    save_mime(db, mid, msg.html, mime_origin, Some(raw))?;
    Ok(mid)
}

pub fn save_mime(
    db: &Connection,
    mid: i64,
    html: Option<String>,
    origin: Option<(&str, u32)>,
    raw: Option<&[u8]>,
) -> Result<()> {
    db.execute(
        r#"INSERT INTO mail_mime(mid,html,source,uid,raw) VALUES(?,?,?,?,?)
           ON CONFLICT(mid) DO UPDATE SET
           html=coalesce(excluded.html,mail_mime.html),
           source=coalesce(excluded.source,mail_mime.source),
           uid=coalesce(excluded.uid,mail_mime.uid),
           raw=coalesce(excluded.raw,mail_mime.raw)"#,
        params![mid, html, origin.map(|o| o.0), origin.map(|o| o.1), raw],
    )?;
    Ok(())
}

pub fn read_mime(db: &Connection, me: &str, mid: i64) -> Result<Option<Option<String>>> {
    use rusqlite::OptionalExtension;
    Ok(db.query_row("SELECT html FROM mail_mime JOIN messages ON messages.id=mail_mime.mid WHERE mid=? AND owner=?",params![mid,me],|r|r.get(0)).optional()?)
}

pub fn read_raw(db: &Connection, me: &str, mid: i64) -> Result<Option<Vec<u8>>> {
    use rusqlite::OptionalExtension;
    Ok(db
        .query_row(
            "SELECT raw FROM mail_mime JOIN messages ON messages.id=mail_mime.mid WHERE mid=? AND owner=?",
            params![mid, me],
            |r| r.get::<_, Option<Vec<u8>>>(0),
        )
        .optional()?
        .flatten())
}

pub struct MessageKey {
    sender: String,
    to: String,
    cc: String,
    bcc: String,
    reply_to: String,
    subject: String,
    pub date: DateTime<Utc>,
    message_id: String,
    in_reply_to: String,
    refs: String,
    auth_results: String,
    list_unsubscribe: String,
}
impl PartialEq for MessageKey {
    fn eq(&self, other: &Self) -> bool {
        // La recuperación de mensajes 1.5 solo puede comparar estos campos.
        self.sender == other.sender
            && self.to == other.to
            && self.subject == other.subject
            && self.date == other.date
    }
}
impl MessageKey {
    pub fn from_headers(headers: &[mailparse::MailHeader<'_>], me: &str) -> Self {
        let get = |key: &str| headers.get_first_value(key).unwrap_or_default();
        let clean_id = |value: String| {
            value
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .trim_matches(['<', '>'])
                .to_owned()
        };
        Self {
            sender: {
                let value = get("From");
                if value.is_empty() { "Desconocido".into() } else { value }
            },
            to: {
                let value = get("To");
                if value.is_empty() { me.to_owned() } else { value }
            },
            cc: get("Cc"),
            bcc: get("Bcc"),
            reply_to: get("Reply-To"),
            subject: get("Subject"),
            date: headers
                .get_first_value("Date")
                .and_then(|d| mailparse::dateparse(&d).ok())
                .and_then(|t| DateTime::from_timestamp(t, 0))
                .unwrap_or_else(Utc::now),
            message_id: clean_id(get("Message-ID")),
            in_reply_to: clean_id(get("In-Reply-To")),
            refs: get("References")
                .split_whitespace()
                .map(|v| v.trim_matches(['<', '>']))
                .collect::<Vec<_>>()
                .join(" "),
            auth_results: headers
                .iter()
                .filter(|h| h.get_key().eq_ignore_ascii_case("Authentication-Results"))
                .map(|h| h.get_value())
                .collect::<Vec<_>>()
                .join("\n"),
            list_unsubscribe: get("List-Unsubscribe"),
        }
    }
    pub fn legacy(db: &Connection, me: &str, mid: i64) -> Result<(Self, String)> {
        let (sender,to,subject,date,body):(String,String,String,String,String)=db.query_row(r#"SELECT sender,"to",subject,date,body FROM messages WHERE owner=? AND id=? AND folder NOT IN ('sent','draft') AND NOT EXISTS(SELECT 1 FROM mail_mime WHERE mid=messages.id)"#,params![me,mid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
        let n:i64=db.query_row(r#"SELECT count(*) FROM messages WHERE owner=? AND sender=? AND "to"=? AND subject=? AND date=?"#,params![me,sender,to,subject,date],|r|r.get(0))?;
        ensure!(
            n == 1 && sender != "Desconocido",
            "No se puede identificar el mensaje de forma única."
        );
        Ok((
            Self {
                sender,
                to,
                cc: String::new(),
                bcc: String::new(),
                reply_to: String::new(),
                subject,
                date: date.parse()?,
                message_id: String::new(),
                in_reply_to: String::new(),
                refs: String::new(),
                auth_results: String::new(),
                list_unsubscribe: String::new(),
            },
            body,
        ))
    }
}
pub struct Decoded {
    pub key: MessageKey,
    pub body: String,
    pub html: Option<String>,
    files: Vec<File>,
}
pub fn decode_message(me: &str, raw: &[u8]) -> Result<Decoded> {
    // Limita la recursión antes del análisis de estructuras MIME no fiables.
    let multipart = raw
        .split(|b| *b == b'\n')
        .filter(|line| {
            let line = line.trim_ascii_start();
            let kind = if line
                .get(..13)
                .is_some_and(|s| s.eq_ignore_ascii_case(b"content-type:"))
            {
                line[13..].trim_ascii_start()
            } else {
                line
            };
            kind.get(..10)
                .is_some_and(|s| s.eq_ignore_ascii_case(b"multipart/"))
        })
        .take(65)
        .count();
    ensure!(
        multipart <= 64,
        "El correo tiene demasiadas partes MIME anidadas."
    );
    let msg = mailparse::parse_mail(raw).context("No se reconoce el correo.")?;
    let header = |key: &str| msg.headers.get_first_value(key);
    ensure!(
        ["From", "To", "Subject", "Date", "Message-ID"]
            .iter()
            .any(|k| header(k).is_some()),
        "No se reconoce la cabecera del correo."
    );
    let mut inline = Inline::default();
    let (mut files, mut plain, mut html) = (vec![], None, None);
    collect_parts(&msg, &mut files, &mut plain, &mut html, &mut inline)?;
    let body = match (plain, html.as_deref()) {
        (Some(p), _) => p,
        (_, Some(h)) => to_text(h)?,
        _ => String::new(),
    };
    Ok(Decoded {
        key: MessageKey::from_headers(&msg.headers, me),
        files,
        body: body.trim().to_owned(),
        html: html
            .filter(|h| !h.trim().is_empty() && h.len() <= MAX_HTML)
            .map(|h| inline.resolve(h)),
    })
}

fn import_file(db: &Connection, me: &str, obj: &Value) -> Result<Value> {
    let data = decode(obj, 64 * 1024 * 1024)?;
    if !data.starts_with(b"From ")
        && !field(obj, "name", 1024)?
            .to_ascii_lowercase()
            .ends_with(".mbox")
    {
        import_one(db, me, &data)?;
        return Ok(json!({"count":1}));
    }
    let mut count = 0;
    let mut raw = Vec::new();
    for line in data.split_inclusive(|c| *c == b'\n') {
        if line.starts_with(b"From ") {
            if count > 0 {
                import_one(db, me, &raw)?;
                raw.clear();
            }
            count += 1;
        } else if count > 0 {
            raw.extend_from_slice(if line.starts_with(b">From ") {
                &line[1..]
            } else {
                line
            });
        }
    }
    ensure!(count > 0, "Archivo MBOX vacío o no reconocido.");
    import_one(db, me, &raw)?;
    Ok(json!({"count":count}))
}

pub fn setting(db: &Connection, owner: &str, key: &str, default: &str) -> String {
    db.query_row(
        "SELECT value FROM mail_settings WHERE owner=? AND key=?",
        params![owner, key],
        |r| r.get::<_, String>(0),
    )
    .unwrap_or_else(|_| default.to_owned())
}

fn set_setting(db: &Connection, owner: &str, key: &str, value: &str) -> Result<()> {
    db.execute(
        "INSERT INTO mail_settings(owner,key,value) VALUES(?,?,?) ON CONFLICT(owner,key) DO UPDATE SET value=excluded.value",
        params![owner, key, value],
    )?;
    Ok(())
}

pub fn enqueue(
    db: &Connection,
    owner: &str,
    message_id: Option<i64>,
    action: &str,
    payload: Value,
) -> Result<()> {
    if owner.ends_with("@local") {
        return Ok(());
    }
    let mut payload=payload;
    if action=="flags" && message_id.is_some() {
        if let Ok(previous)=db.query_row("SELECT payload FROM mail_outbox WHERE owner=? AND message_id=? AND action='flags' AND state IN ('pending','error') ORDER BY id DESC LIMIT 1",params![owner,message_id],|r|r.get::<_,String>(0)) {
            if let Ok(old)=serde_json::from_str::<Value>(&previous) {
                for key in ["starred","unread","answered"] {
                    if payload[key].is_null() && old[key].is_boolean(){payload[key]=old[key].clone();}
                }
            }
        }
    }
    let now = Utc::now().to_rfc3339();
    // Las operaciones repetidas sobre el mismo mensaje se fusionan: solo
    // importa el estado final de banderas, etiqueta, movimiento o borrador.
    if matches!(action, "flags" | "move" | "replace_draft" | "label")
        && message_id.is_some()
        && db.execute(
            "UPDATE mail_outbox SET payload=?,state='pending',next_try='',updated=? WHERE owner=? AND message_id=? AND action=? AND state IN ('pending','error')",
            params![payload.to_string(), now, owner, message_id, action],
        )? > 0
    {
        return Ok(());
    }
    db.execute(
        "INSERT INTO mail_outbox(owner,message_id,action,payload,created,updated) VALUES(?,?,?,?,?,?)",
        params![owner, message_id, action, payload.to_string(), now, now],
    )?;
    Ok(())
}

fn remote_snapshot(db: &Connection, id: i64) -> Option<Value> {
    db.query_row(
        "SELECT owner,remote_folder,remote_uid,remote_uidvalidity,message_id FROM messages WHERE id=?",
        [id],
        |r| {
            Ok(json!({
                "owner": r.get::<_, String>(0)?,
                "remote_folder": r.get::<_, String>(1)?,
                "remote_uid": r.get::<_, Option<i64>>(2)?,
                "remote_uidvalidity": r.get::<_, Option<i64>>(3)?,
                "message_id": r.get::<_, String>(4)?,
            }))
        },
    )
    .ok()
}

fn queue_change(db: &Connection, id: i64, action: &str, mut payload: Value) -> Result<()> {
    let Some(snapshot) = remote_snapshot(db, id) else {
        return Ok(());
    };
    let owner = snapshot["owner"].as_str().unwrap_or_default().to_owned();
    if matches!(action,"flags"|"move"|"label") && snapshot["remote_uid"].is_null() &&
        db.query_row("SELECT label='Importado' OR folder='scheduled' FROM messages WHERE id=?",[id],|r|r.get::<_,bool>(0)).unwrap_or(false) {
        return Ok(());
    }
    if let (Some(target), Some(source)) = (payload.as_object_mut(), snapshot.as_object()) {
        for (key, value) in source {
            target.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    enqueue(db, &owner, Some(id), action, payload)
}

fn auth_status(auth_results: &str) -> Value {
    let lower = auth_results.to_ascii_lowercase();
    let status = |name: &str| {
        if lower.contains(&format!("{name}=pass")) {
            "pass"
        } else if lower.contains(&format!("{name}=fail")) {
            "fail"
        } else if lower.contains(&format!("{name}=softfail")) {
            "softfail"
        } else if lower.contains(&format!("{name}=neutral")) {
            "neutral"
        } else if lower.contains(&format!("{name}=none")) {
            "none"
        } else {
            "unknown"
        }
    };
    json!({"spf":status("spf"),"dkim":status("dkim"),"dmarc":status("dmarc")})
}

fn domain_of(address: &str) -> String {
    address
        .rsplit_once('@')
        .map(|(_, domain)| domain.trim_matches(['>', ' ', '\t']).to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn security_warnings(
    sender: &str,
    reply_to: &str,
    subject: &str,
    body: &str,
    auth_results: &str,
    attachments: &[Value],
) -> Vec<String> {
    let mut warnings = Vec::new();
    let sender_addresses = addresses(sender);
    let sender_email = sender_addresses
        .first()
        .map(|(_, email)| email.as_str())
        .unwrap_or_default();
    let display = sender_addresses
        .first()
        .map(|(name, _)| name.as_str())
        .unwrap_or_default();
    let auth = auth_status(auth_results);
    if auth["dmarc"] == "fail" || auth["dkim"] == "fail" || auth["spf"] == "fail" {
        warnings.push("La autenticación del remitente ha fallado (SPF, DKIM o DMARC).".into());
    }
    if !reply_to.is_empty() {
        let reply_domain = addresses(reply_to)
            .first()
            .map(|(_, email)| domain_of(email))
            .unwrap_or_default();
        if !reply_domain.is_empty() && reply_domain != domain_of(sender_email) {
            warnings.push(format!(
                "Las respuestas irían a otro dominio ({reply_domain}), distinto del remitente."
            ));
        }
    }
    let display_lower = display.to_ascii_lowercase();
    if display.contains('@') && !display_lower.contains(sender_email) {
        warnings.push("El nombre visible parece otra dirección de correo.".into());
    }
    for brand in [
        "google", "microsoft", "outlook", "apple", "amazon", "paypal", "banco", "correos",
        "dgt", "hacienda",
    ] {
        if display_lower.contains(brand) && !domain_of(sender_email).contains(brand) {
            warnings.push(format!(
                "El nombre visible menciona «{brand}», pero el dominio real es {}.",
                domain_of(sender_email)
            ));
            break;
        }
    }
    let text = format!("{subject}\n{body}").to_ascii_lowercase();
    let pressure = [
        "urgente",
        "tu cuenta será bloqueada",
        "cuenta bloqueada",
        "verifica tu contraseña",
        "confirma tu contraseña",
        "pago pendiente",
        "tarjeta de regalo",
        "transferencia inmediata",
        "actúa ahora",
    ];
    if pressure.iter().any(|word| text.contains(word))
        && (text.contains("http://") || text.contains("https://") || !attachments.is_empty())
    {
        warnings.push("El mensaje usa presión o urgencia y pide abrir un enlace o adjunto.".into());
    }
    if body.contains("xn--") {
        warnings.push("Hay un dominio internacionalizado (punycode); comprueba que no imita a otro.".into());
    }
    for file in attachments {
        let name = file["name"].as_str().unwrap_or_default().to_ascii_lowercase();
        let risky = [
            ".exe", ".scr", ".bat", ".cmd", ".ps1", ".vbs", ".js", ".jse", ".jar", ".msi",
            ".com", ".hta", ".lnk", ".iso", ".img", ".docm", ".xlsm", ".pptm",
        ];
        if risky.iter().any(|ext| name.ends_with(ext)) {
            warnings.push(format!("Adjunto potencialmente peligroso: {name}"));
        }
        let parts: Vec<_> = name.rsplit('.').collect();
        if parts.len() > 2
            && matches!(parts[1], "pdf" | "doc" | "docx" | "xls" | "xlsx" | "jpg" | "png")
        {
            warnings.push(format!("El adjunto {name} tiene una doble extensión engañosa."));
        }
    }
    warnings.sort();
    warnings.dedup();
    warnings
}

fn rule_matches(rule: &Value, message: &Value) -> bool {
    let field = rule["field"].as_str().unwrap_or("from");
    let haystack = match field {
        "from" => message["sender"].as_str().unwrap_or_default(),
        "to" => message["to"].as_str().unwrap_or_default(),
        "cc" => message["cc"].as_str().unwrap_or_default(),
        "subject" => message["subject"].as_str().unwrap_or_default(),
        "body" => message["body"].as_str().unwrap_or_default(),
        "label" => message["label"].as_str().unwrap_or_default(),
        "attachment" => {
            if message["attachments"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
            {
                "sí"
            } else {
                "no"
            }
        }
        _ => "",
    }
    .to_ascii_lowercase();
    let pattern = rule["pattern"].as_str().unwrap_or_default().to_ascii_lowercase();
    match rule["operator"].as_str().unwrap_or("contains") {
        "equals" => haystack.trim() == pattern.trim(),
        "starts" => haystack.starts_with(&pattern),
        "ends" => haystack.ends_with(&pattern),
        "not_contains" => !haystack.contains(&pattern),
        "regex" => Regex::new(&pattern).is_ok_and(|re| re.is_match(&haystack)),
        _ => haystack.contains(&pattern),
    }
}

/// Aplica reglas a un mensaje recién llegado o importado. Devuelve si debe
/// notificarse. Las acciones remotas quedan en la cola de salida.
pub fn apply_rules(db: &Connection, owner: &str, mid: i64) -> Result<bool> {
    let message = message_json(db, mid)?;
    let mut stmt = db.prepare(
        "SELECT id,name,field,operator,pattern,action,action_value,stop FROM mail_rules WHERE owner=? AND enabled=1 ORDER BY priority,id",
    )?;
    let rules = stmt
        .query_map([owner], |r| {
            Ok(json!({
                "id":r.get::<_,i64>(0)?,"name":r.get::<_,String>(1)?,
                "field":r.get::<_,String>(2)?,"operator":r.get::<_,String>(3)?,
                "pattern":r.get::<_,String>(4)?,"action":r.get::<_,String>(5)?,
                "action_value":r.get::<_,String>(6)?,"stop":r.get::<_,bool>(7)?
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    let mut notify = true;
    for rule in rules {
        if !rule_matches(&rule, &message) {
            continue;
        }
        let value = rule["action_value"].as_str().unwrap_or_default();
        match rule["action"].as_str().unwrap_or_default() {
            "label" => {
                db.execute(
                    "UPDATE messages SET label=? WHERE id=? AND owner=?",
                    params![value, mid, owner],
                )?;
                db.execute(
                    "INSERT OR IGNORE INTO message_labels(mid,label) VALUES(?,?)",
                    params![mid, value],
                )?;
                queue_change(db, mid, "label", json!({"label":value}))?;
            }
            "star" => {
                db.execute("UPDATE messages SET starred=1 WHERE id=?", [mid])?;
                queue_change(db, mid, "flags", json!({"starred":true}))?;
            }
            "read" => {
                db.execute("UPDATE messages SET unread=0 WHERE id=?", [mid])?;
                queue_change(db, mid, "flags", json!({"unread":false}))?;
            }
            "archive" | "trash" | "spam" | "inbox" => {
                let folder = rule["action"].as_str().unwrap();
                db.execute(
                    "UPDATE messages SET folder=? WHERE id=? AND owner=?",
                    params![folder, mid, owner],
                )?;
                queue_change(db, mid, "move", json!({"target":folder}))?;
            }
            "move" => {
                db.execute(
                    "UPDATE messages SET folder=? WHERE id=? AND owner=?",
                    params![value, mid, owner],
                )?;
                queue_change(db, mid, "move", json!({"target":value}))?;
            }
            "snooze" => {
                let hours = value.parse::<i64>().unwrap_or(24).clamp(1, 24 * 365);
                db.execute(
                    "UPDATE messages SET folder='snoozed',snoozed_until=? WHERE id=? AND owner=?",
                    params![(Utc::now() + chrono::Duration::hours(hours)).to_rfc3339(), mid, owner],
                )?;
            }
            "mute" => notify = false,
            _ => {}
        }
        if rule["stop"] == true {
            break;
        }
    }
    Ok(notify)
}

fn message_json(db: &Connection, mid: i64) -> Result<Value> {
    let mut stmt = db.prepare(
        r#"SELECT id,owner,sender,"to",cc,bcc,reply_to,subject,body,date,folder,starred,unread,label,
           message_id,in_reply_to,refs,thread_key,remote_folder,remote_uid,snoozed_until,
           reminder_at,scheduled_at,send_state,auth_results,list_unsubscribe,answered
           FROM messages WHERE id=?"#,
    )?;
    let mut rows = stmt.query([mid])?;
    let row = rows.next()?.context("Mensaje inexistente")?;
    let text = |i: usize| row.get::<_, Option<String>>(i).map(|v| v.unwrap_or_default());
    let attachments = attachments_json(db, mid)?;
    Ok(json!({
        "id":row.get::<_,i64>(0)?,"owner":text(1)?,"sender":text(2)?,"to":text(3)?,
        "cc":text(4)?,"bcc":text(5)?,"reply_to":text(6)?,"subject":text(7)?,"body":text(8)?,
        "date":text(9)?,"folder":text(10)?,"starred":row.get::<_,bool>(11)?,
        "unread":row.get::<_,bool>(12)?,"label":text(13)?,"message_id":text(14)?,
        "in_reply_to":text(15)?,"refs":text(16)?,"thread_key":text(17)?,
        "remote_folder":text(18)?,"remote_uid":row.get::<_,Option<i64>>(19)?,
        "snoozed_until":text(20)?,"reminder_at":text(21)?,"scheduled_at":text(22)?,
        "send_state":text(23)?,"auth_results":text(24)?,"list_unsubscribe":text(25)?,
        "answered":row.get::<_,bool>(26)?,"attachments":attachments
    }))
}

fn attachments_json(db: &Connection, mid: i64) -> Result<Vec<Value>> {
    let mut stmt =
        db.prepare("SELECT id,name,length(data),coalesce(mime,'') FROM attachments WHERE mid=? ORDER BY id")?;
    let rows = stmt.query_map([mid], |r| {
        Ok(json!({"id":r.get::<_,i64>(0)?,"name":r.get::<_,String>(1)?,
                  "size":r.get::<_,i64>(2)?,"mime":r.get::<_,String>(3)?}))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Convierte el marcado sencillo del editor de correo a HTML seguro. Solo se
/// conservan etiquetas de formato y enlaces http/https/mailto.
pub fn rich_html(body: &str, supplied: &str) -> String {
    let source = if supplied.trim().is_empty() {
        body
    } else {
        supplied
    };
    let mut out = escape_html(source);
    for (open, close) in [
        ("&lt;b&gt;", "<b>"),
        ("&lt;/b&gt;", "</b>"),
        ("&lt;strong&gt;", "<strong>"),
        ("&lt;/strong&gt;", "</strong>"),
        ("&lt;i&gt;", "<i>"),
        ("&lt;/i&gt;", "</i>"),
        ("&lt;em&gt;", "<em>"),
        ("&lt;/em&gt;", "</em>"),
        ("&lt;u&gt;", "<u>"),
        ("&lt;/u&gt;", "</u>"),
        ("&lt;br&gt;", "<br>"),
        ("&lt;br/&gt;", "<br>"),
        ("&lt;p&gt;", "<p>"),
        ("&lt;/p&gt;", "</p>"),
        ("&lt;ul&gt;", "<ul>"),
        ("&lt;/ul&gt;", "</ul>"),
        ("&lt;ol&gt;", "<ol>"),
        ("&lt;/ol&gt;", "</ol>"),
        ("&lt;li&gt;", "<li>"),
        ("&lt;/li&gt;", "</li>"),
        ("&lt;blockquote&gt;", "<blockquote>"),
        ("&lt;/blockquote&gt;", "</blockquote>"),
        ("&lt;code&gt;", "<code>"),
        ("&lt;/code&gt;", "</code>"),
    ] {
        out = out.replace(open, close);
    }
    if let Ok(re) = Regex::new(r#"&lt;a href=&quot;((?:https?|mailto):[^&quot;]+)&quot;&gt;"#) {
        out = re.replace_all(&out, "<a href=\"$1\">").into_owned();
    }
    out = out.replace("&lt;/a&gt;", "</a>");
    format!(
        "<div style=\"font-family:Arial,sans-serif;font-size:15px;line-height:1.5\">{}</div>",
        out.replace('\n', "<br>")
    )
}

pub fn plain_from_markup(body: &str) -> String {
    let with_breaks = Regex::new(r"(?i)<(?:br|/p|/li|/div)\b[^>]*>")
        .map(|re| re.replace_all(body, "\n").into_owned())
        .unwrap_or_else(|_| body.to_owned());
    let plain = Regex::new(r"<[^>]*>")
        .map(|re| re.replace_all(&with_breaks, "").into_owned())
        .unwrap_or(with_breaks);
    html_escape::decode_html_entities(&plain).into_owned()
}

fn parse_recipients(raw: &str) -> Result<(BTreeSet<String>, BTreeSet<String>)> {
    let local_re = Regex::new(LOCAL)?;
    let external_re = Regex::new(EXTERNAL)?;
    let mut local = BTreeSet::new();
    let mut external = BTreeSet::new();
    for (_, addr) in addresses(raw) {
        let lower = addr.to_ascii_lowercase();
        if local_re.is_match(&lower) {
            local.insert(lower);
        } else {
            ensure!(
                external_re.is_match(&addr) && addr.parse::<lettre::Address>().is_ok(),
                "Comprueba las direcciones de correo: {addr}"
            );
            external.insert(addr);
        }
    }
    // addresses() ignora tokens sin @; en redacción deben ser un error.
    for token in raw.split([',', ';']).map(str::trim).filter(|s| !s.is_empty()) {
        ensure!(token.contains('@'), "Comprueba las direcciones de correo: {token}");
    }
    Ok((local, external))
}

fn generate_message_id(owner: &str) -> String {
    let domain = owner.rsplit_once('@').map(|(_, d)| d).unwrap_or("brisa.local");
    let mut random = [0u8; 12];
    let _ = getrandom::fill(&mut random);
    format!(
        "{}.{}@{}",
        Utc::now().timestamp_millis(),
        STANDARD.encode(random).replace(['+', '/', '='], ""),
        domain
    )
}

fn profile_value(db: &Connection, owner: &str, column: &str) -> String {
    let sql = match column {
        "display_name" => "SELECT coalesce(display_name,'') FROM profiles WHERE email=?",
        "signature" => "SELECT coalesce(signature,'') FROM profiles WHERE email=?",
        "reply_to" => "SELECT coalesce(reply_to,'') FROM profiles WHERE email=?",
        _ => return String::new(),
    };
    db.query_row(sql, [owner], |r| r.get::<_, String>(0))
        .unwrap_or_default()
}

fn list(db: &Connection, me: &str) -> Result<Value> {
    let unified = me == "*";
    let mut files = HashMap::<i64, Vec<Value>>::new();
    {
        let mut stmt = db.prepare(
            "SELECT a.mid,a.id,a.name,length(a.data),coalesce(a.mime,'') FROM attachments a JOIN messages m ON a.mid=m.id WHERE (? OR m.owner=?)",
        )?;
        let mut rows = stmt.query(params![unified, me])?;
        while let Some(row) = rows.next()? {
            files.entry(row.get(0)?).or_default().push(json!({
                "id":row.get::<_,i64>(1)?,"name":row.get::<_,String>(2)?,
                "size":row.get::<_,i64>(3)?,"mime":row.get::<_,String>(4)?
            }));
        }
    }
    let mut msgs = Vec::new();
    {
        let mut stmt = db.prepare(
            r#"SELECT id,owner,sender,"to",cc,bcc,reply_to,subject,body,date,folder,starred,unread,label,
               message_id,in_reply_to,refs,thread_key,remote_folder,remote_uid,snoozed_until,
               reminder_at,scheduled_at,send_state,auth_results,list_unsubscribe,answered
               FROM messages WHERE (? OR owner=?) AND id NOT IN (SELECT mid FROM legacy_demo)
               ORDER BY date DESC,id DESC"#,
        )?;
        let mut rows = stmt.query(params![unified, me])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let text = |i: usize| row.get::<_, Option<String>>(i).map(|v| v.unwrap_or_default());
            let attachments = files.remove(&id).unwrap_or_default();
            let sender = text(2)?;
            let reply_to = text(6)?;
            let subject = text(7)?;
            let body = text(8)?;
            let auth_results = text(24)?;
            let warnings = security_warnings(
                &sender,
                &reply_to,
                &subject,
                &body,
                &auth_results,
                &attachments,
            );
            msgs.push(json!({
                "id":id,"owner":text(1)?,"sender":sender,"to":text(3)?,"cc":text(4)?,
                "bcc":text(5)?,"reply_to":reply_to,"subject":subject,"body":body,
                "date":text(9)?,"folder":text(10)?,"starred":row.get::<_,bool>(11)?,
                "unread":row.get::<_,bool>(12)?,"label":text(13)?,"message_id":text(14)?,
                "in_reply_to":text(15)?,"refs":text(16)?,"thread_key":text(17)?,
                "remote_folder":text(18)?,"remote_uid":row.get::<_,Option<i64>>(19)?,
                "snoozed_until":text(20)?,"reminder_at":text(21)?,"scheduled_at":text(22)?,
                "send_state":text(23)?,"auth_results":auth_results,
                "auth":auth_status(&auth_results),"list_unsubscribe":text(25)?,
                "answered":row.get::<_,bool>(26)?,"attachments":attachments,
                "warnings":warnings
            }));
        }
    }
    let account_rows = {
        let mut stmt = db.prepare(
            "SELECT email,coalesce(display_name,''),coalesce(signature,''),coalesce(reply_to,''),coalesce(remember_secret,0) FROM profiles ORDER BY email",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(json!({"email":r.get::<_,String>(0)?,"display_name":r.get::<_,String>(1)?,
                      "signature":r.get::<_,String>(2)?,"reply_to":r.get::<_,String>(3)?,
                      "remembered":r.get::<_,bool>(4)?,
                      "connected":crate::imap::enabled(&r.get::<_,String>(0)?)}))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let accounts: Vec<_> = account_rows
        .iter()
        .filter_map(|a| a["email"].as_str().map(str::to_owned))
        .collect();
    let owner_for_settings = if unified {
        accounts.first().map(String::as_str).unwrap_or_default()
    } else {
        me
    };
    let mut settings = json!({
        "notifications": setting(db, owner_for_settings, "notifications", "1") == "1",
        "tray": setting(db, owner_for_settings, "tray", "1") == "1",
        "close_to_tray": setting(db, owner_for_settings, "close_to_tray", "0") == "1",
        "undo_seconds": setting(db, owner_for_settings, "undo_seconds", "10").parse::<i64>().unwrap_or(10),
        "threads": setting(db, owner_for_settings, "threads", "1") == "1",
        "unified": setting(db, owner_for_settings, "unified", "0") == "1",
    });
    if let Some(map) = settings.as_object_mut() {
        map.insert(
            "signature".into(),
            json!(profile_value(db, owner_for_settings, "signature")),
        );
        map.insert(
            "display_name".into(),
            json!(profile_value(db, owner_for_settings, "display_name")),
        );
        map.insert(
            "reply_to".into(),
            json!(profile_value(db, owner_for_settings, "reply_to")),
        );
    }
    let folders = {
        let mut stmt = db.prepare(
            "SELECT owner,remote_name,local_folder,coalesce(partial,0),coalesce(last_sync,'') FROM mail_folders WHERE (? OR owner=?) ORDER BY owner,local_folder,remote_name",
        )?;
        let rows = stmt.query_map(params![unified, me], |r| {
            Ok(json!({"owner":r.get::<_,String>(0)?,"remote":r.get::<_,String>(1)?,
                      "local":r.get::<_,String>(2)?,"partial":r.get::<_,bool>(3)?,
                      "last_sync":r.get::<_,String>(4)?}))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let contacts = {
        let mut stmt = db.prepare(
            "SELECT owner,email,name,uses,favorite FROM contacts WHERE (? OR owner=?) ORDER BY favorite DESC,uses DESC,email LIMIT 500",
        )?;
        let rows = stmt.query_map(params![unified, me], |r| {
            Ok(json!({"owner":r.get::<_,String>(0)?,"email":r.get::<_,String>(1)?,
                      "name":r.get::<_,String>(2)?,"uses":r.get::<_,i64>(3)?,
                      "favorite":r.get::<_,bool>(4)?}))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let rules = {
        let mut stmt = db.prepare(
            "SELECT id,owner,name,enabled,priority,field,operator,pattern,action,action_value,stop FROM mail_rules WHERE (? OR owner=?) ORDER BY priority,id",
        )?;
        let rows = stmt.query_map(params![unified, me], |r| {
            Ok(json!({"id":r.get::<_,i64>(0)?,"owner":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?,
                      "enabled":r.get::<_,bool>(3)?,"priority":r.get::<_,i64>(4)?,"field":r.get::<_,String>(5)?,
                      "operator":r.get::<_,String>(6)?,"pattern":r.get::<_,String>(7)?,"action":r.get::<_,String>(8)?,
                      "action_value":r.get::<_,String>(9)?,"stop":r.get::<_,bool>(10)?}))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let templates = {
        let mut stmt = db.prepare(
            "SELECT id,owner,name,subject,body FROM mail_templates WHERE (? OR owner=?) ORDER BY name",
        )?;
        let rows = stmt.query_map(params![unified, me], |r| {
            Ok(json!({"id":r.get::<_,i64>(0)?,"owner":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?,
                      "subject":r.get::<_,String>(3)?,"body":r.get::<_,String>(4)?}))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let trusted = {
        let mut stmt = db.prepare(
            "SELECT owner,sender,load_images FROM trusted_senders WHERE (? OR owner=?) ORDER BY sender",
        )?;
        let rows = stmt.query_map(params![unified, me], |r| {
            Ok(json!({"owner":r.get::<_,String>(0)?,"sender":r.get::<_,String>(1)?,
                      "load_images":r.get::<_,bool>(2)?}))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let saved = {
        let mut stmt = db.prepare(
            "SELECT id,owner,name,query FROM saved_searches WHERE (? OR owner=?) ORDER BY name",
        )?;
        let rows = stmt.query_map(params![unified, me], |r| {
            Ok(json!({"id":r.get::<_,i64>(0)?,"owner":r.get::<_,String>(1)?,
                      "name":r.get::<_,String>(2)?,"query":r.get::<_,String>(3)?}))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let stuck_move=db.query_row(
        "SELECT o.id,o.owner,o.payload,o.updated,coalesce(m.subject,'Correo ya ausente del equipo') FROM mail_outbox o LEFT JOIN messages m ON m.id=o.message_id AND m.owner=o.owner WHERE o.state='error' AND o.action='move' AND (? OR o.owner=?) AND json_valid(o.payload) AND (coalesce(json_extract(o.payload,'$.remote_folder'),'')='' OR json_extract(o.payload,'$.remote_uid') IS NULL) ORDER BY o.id LIMIT 1",
        params![unified,me],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"owner":r.get::<_,String>(1)?,"payload":r.get::<_,String>(2)?,"updated":r.get::<_,String>(3)?,"subject":r.get::<_,String>(4)?}))).unwrap_or(Value::Null);
    let last_failure:String=db.query_row("SELECT action || ' · ' || last_error FROM mail_outbox WHERE state='error' AND (? OR owner=?) ORDER BY updated DESC LIMIT 1",params![me=="*",me],|r|r.get(0)).unwrap_or_default();
    let outbox_pending: i64 = db.query_row(
        "SELECT count(*) FROM mail_outbox WHERE state IN ('pending','error') AND (? OR owner=?)",
        params![unified, me],
        |r| r.get(0),
    )?;
    let unread_total = msgs
        .iter()
        .filter(|m| m["folder"] == "inbox" && m["unread"] == true)
        .count();
    let smtp = unified
        || crate::setup::session(me).is_some()
        || (!env("SMTP_HOST").is_empty()
            && !sender().is_empty()
            && (me.ends_with("@local") || sender().eq_ignore_ascii_case(me)));
    Ok(json!({
        "me":me,"unified":unified,"imap":unified || crate::imap::enabled(me),"smtp":smtp,
        "accounts":accounts,"account_details":account_rows,"messages":msgs,
        "folders":folders,"contacts":contacts,"rules":rules,"templates":templates,
        "trusted":trusted,"saved_searches":saved,"settings":settings,
        "stuck_move":stuck_move,"last_failure":last_failure,"outbox_pending":outbox_pending,"unread_total":unread_total
    }))
}

pub fn cancel_move(db:&Connection, item:&Value)->Result<()> {
    let n=db.execute("DELETE FROM mail_outbox WHERE id=? AND owner=? AND action='move' AND state='error' AND payload=? AND updated=?",
        params![item["id"].as_i64(),item["owner"].as_str(),item["payload"].as_str(),item["updated"].as_str()])?;
    ensure!(n==1,"El movimiento ha cambiado. Vuelve a comprobarlo.");
    Ok(())
}

fn update(db: &Connection, me: &str, obj: &Value) -> Result<Value> {
    if let Some(folder)=obj["empty_folder"].as_str(){
        ensure!(matches!(folder,"spam"|"trash") && obj["owner"]==me,"La cuenta o carpeta ha cambiado.");
        let ids=obj["ids"].as_array().context("Confirma la lista de mensajes.")?;
        let mut count=0;
        for value in ids {
            let id=value.as_i64().context("Identificador inválido")?;
            let Some(mut snapshot)=remote_snapshot(db,id) else { continue };
            let owner=snapshot["owner"].as_str().unwrap_or_default().to_owned();
            if owner!=me && me!="*" {continue;}
            let eligible:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE id=? AND owner=? AND folder=? AND NOT EXISTS(SELECT 1 FROM mail_outbox WHERE message_id=messages.id AND action IN ('move','delete','replace_draft','append_sent')))",params![id,owner,folder],|r|r.get(0))?;
            if !eligible {continue;}
            let local=owner.ends_with("@local") || db.query_row("SELECT label='Importado' AND remote_uid IS NULL AND coalesce(remote_folder,'')='' FROM messages WHERE id=?",[id],|r|r.get::<_,bool>(0)).unwrap_or(false);
            if !local {
                let bound:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM messages m JOIN mail_folders f ON f.owner=m.owner AND f.remote_name=m.remote_folder AND f.uidvalidity=m.remote_uidvalidity WHERE m.id=? AND f.local_folder=? AND m.remote_uid>0)",params![id,folder],|r|r.get(0))?;
                if !bound {continue;}
            }
            if folder=="spam" {
                if !local {snapshot["target"]=json!("trash");enqueue(db,&owner,Some(id),"move",snapshot)?;}
                db.execute("UPDATE messages SET folder='trash' WHERE id=? AND owner=?",params![id,owner])?;
            } else {
                if !local {snapshot["bulk"]=json!(true);enqueue(db,&owner,Some(id),"delete",snapshot)?;}
                db.execute("DELETE FROM message_labels WHERE mid=?",[id])?;
                db.execute("DELETE FROM messages WHERE id=? AND owner=?",params![id,owner])?;
            }
            count+=1usize;
        }
        return Ok(json!({"ok":true,"count":count,"skipped":ids.len()-count}));
    }
    let ids = obj["ids"].as_array().context("Selección no válida.")?;
    let folder = obj["folder"].as_str();
    if let Some(f) = folder {
        ensure!(
            matches!(
                f,
                "inbox" | "sent" | "archive" | "draft" | "trash" | "spam" | "snoozed"
                    | "scheduled"
            ) || f.starts_with("custom:"),
            "Carpeta no válida."
        );
    }
    let label = if obj.get("label").is_some() {
        Some(field(obj, "label", 100)?)
    } else {
        None
    };
    for raw_id in ids {
        let id = raw_id.as_i64().context("Identificador no válido.")?;
        let owner: String = db
            .query_row("SELECT owner FROM messages WHERE id=?", [id], |r| r.get(0))
            .context("Mensaje inexistente")?;
        ensure!(me == "*" || owner == me, "Mensaje de otra cuenta");
        if obj["permanent_delete"] == true {
            let snapshot = remote_snapshot(db, id).context("Falta el mensaje")?;
            let local = owner.ends_with("@local") || db.query_row(
                "SELECT label='Importado' AND remote_uid IS NULL AND remote_folder='' FROM messages WHERE id=?",
                [id],|r|r.get::<_,bool>(0))?;
            if !local {
                let bound:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM messages m
                    JOIN mail_folders f ON f.owner=m.owner AND f.remote_name=m.remote_folder
                    AND f.uidvalidity=m.remote_uidvalidity AND f.local_folder='trash'
                    WHERE m.id=? AND m.owner=? AND m.folder='trash' AND m.remote_uid>0
                    AND NOT EXISTS(SELECT 1 FROM mail_outbox WHERE message_id=m.id AND owner=m.owner
                    AND action IN ('move','delete','replace_draft','append_sent') AND state IN ('pending','error')))",
                    params![id,owner],|r|r.get(0))?;
                ensure!(bound,"Espera a que se sincronice la papelera y vuelve a confirmar el borrado.");
                enqueue(db, &owner, Some(id), "delete", snapshot)?;
            }
            db.execute("DELETE FROM mail_outbox WHERE owner=? AND message_id=? AND action IN ('flags','label')",params![owner,id])?;
            db.execute("DELETE FROM messages WHERE id=? AND owner=?", params![id, owner])?;
            continue;
        }
        db.execute(
            r#"UPDATE messages SET folder=coalesce(?,folder),starred=coalesce(?,starred),
               unread=coalesce(?,unread),label=coalesce(?,label),
               snoozed_until=coalesce(?,snoozed_until),reminder_at=coalesce(?,reminder_at),
               reminder_done=CASE WHEN ? IS NOT NULL THEN 0 ELSE reminder_done END,
               scheduled_at=coalesce(?,scheduled_at),
               send_state=CASE WHEN ?='draft' THEN '' ELSE send_state END
               WHERE owner=? AND id=?"#,
            params![
                folder,
                obj["starred"].as_bool(),
                obj["unread"].as_bool(),
                label,
                obj["snoozed_until"].as_str(),
                obj["reminder_at"].as_str(),
                obj["reminder_at"].as_str(),
                obj["scheduled_at"].as_str(),
                folder,
                owner,
                id
            ],
        )?;
        if let Some(label) = label {
            if label.is_empty() {
                db.execute("DELETE FROM message_labels WHERE mid=?", [id])?;
            } else {
                db.execute(
                    "INSERT OR IGNORE INTO message_labels(mid,label) VALUES(?,?)",
                    params![id, label],
                )?;
            }
            queue_change(db, id, "label", json!({"label":label}))?;
        }
        if obj["starred"].is_boolean() || obj["unread"].is_boolean() {
            queue_change(
                db,
                id,
                "flags",
                json!({"starred":obj["starred"],"unread":obj["unread"]}),
            )?;
        }
        if let Some(target) = folder {
            if !matches!(target, "snoozed" | "scheduled") {
                if target == "draft" {
                    queue_change(db, id, "replace_draft", json!({}))?;
                } else {
                    queue_change(db, id, "move", json!({"target":target}))?;
                }
            }
        }
    }
    Ok(json!({"ok":true}))
}

fn composed_files(db: &Connection, me: &str, obj: &Value) -> Result<Vec<File>> {
    let mut files = Vec::new();
    let mut total = 0;
    for item in obj["attachments"].as_array().into_iter().flatten() {
        let file = if item.get("data").is_some() {
            let name = field(item, "name", 255)?.replace(['\r', '\n'], "");
            (
                if name.is_empty() {
                    "adjunto".to_owned()
                } else {
                    name
                },
                decode(item, LIMIT)?,
                field(item, "mime", 200).unwrap_or("application/octet-stream").to_owned(),
            )
        } else {
            let aid = item["id"].as_i64().context("Adjunto no válido.")?;
            if me == "*" {
                attachment_any(db, aid)?.1
            } else {
                attachment(db, me, aid)?
            }
        };
        total += file.1.len();
        ensure!(total <= LIMIT, "Los adjuntos superan los 25 MB.");
        files.push(file);
    }
    Ok(files)
}

fn save_composed(
    db: &Connection,
    owner: &str,
    obj: &Value,
    folder: &str,
    scheduled_at: &str,
) -> Result<i64> {
    let subject = field(obj, "subject", 1024)?;
    ensure!(
        !subject.contains(['\n', '\r']),
        "El asunto debe ocupar una sola línea."
    );
    let to = field(obj, "to", 8192)?.trim();
    let cc = field(obj, "cc", 8192)?.trim();
    let bcc = field(obj, "bcc", 8192)?.trim();
    let body_markup = field(obj, "body", 5_000_000)?;
    let (body, html) = if obj["visual_html"].is_string() {
        let visual = crate::editor::Editor::new(field(obj, "visual_html", 15_000_000)?);
        ensure!(visual.text() == body_markup, "El texto y el formato del borrador no coinciden.");
        (body_markup.to_owned(), visual.safe_html())
    } else {
        (plain_from_markup(body_markup), rich_html(body_markup, field(obj, "html", 5_000_000).unwrap_or_default()))
    };
    let files = composed_files(db, owner, obj)?;
    let existing_id = obj["id"].as_i64().filter(|id| *id != 0);
    let message_id = existing_id
        .and_then(|id| {
            db.query_row(
                "SELECT message_id FROM messages WHERE id=? AND owner=?",
                params![id, owner],
                |r| r.get::<_, String>(0),
            )
            .ok()
        })
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| generate_message_id(owner));
    let in_reply_to = field(obj, "in_reply_to", 1024).unwrap_or_default();
    let refs = field(obj, "refs", 8192).unwrap_or_default();
    let reply_to = {
        let supplied = field(obj, "reply_to", 1024).unwrap_or_default();
        if supplied.is_empty() {
            profile_value(db, owner, "reply_to")
        } else {
            supplied.to_owned()
        }
    };
    let id = if let Some(id) = existing_id {
        let changed = db.execute(
            r#"UPDATE messages SET sender=?, "to"=?,cc=?,bcc=?,reply_to=?,subject=?,body=?,
               folder=?,date=?,message_id=?,in_reply_to=?,refs=?,thread_key=?,
               scheduled_at=?,send_state=? WHERE id=? AND owner=?
               AND folder IN ('draft','scheduled')"#,
            params![
                owner,
                to,
                cc,
                bcc,
                reply_to,
                subject,
                body,
                folder,
                Utc::now().to_rfc3339(),
                message_id,
                in_reply_to,
                refs,
                thread_key(subject, &message_id, in_reply_to, refs),
                scheduled_at,
                if folder == "scheduled" { "queued" } else { "" },
                id,
                owner
            ],
        )?;
        ensure!(changed == 1, "Borrador inexistente o ya enviado.");
        db.execute("DELETE FROM attachments WHERE mid=?", [id])?;
        for (name, data, mime) in &files {
            db.execute(
                "INSERT INTO attachments(mid,name,data,mime) VALUES(?,?,?,?)",
                params![id, name, data, mime],
            )?;
        }
        id
    } else {
        let display_name = profile_value(db, owner, "display_name");
        Mail {
            sender: owner,
            sender_name: &display_name,
            to,
            cc,
            bcc,
            reply_to: &reply_to,
            subject,
            body: &body,
            html: Some(&html),
            files: &files,
            message_id: &message_id,
            in_reply_to,
            refs,
            ..Default::default()
        }
        .save(db, owner, folder, Utc::now(), false, false, "")?
    };
    db.execute(
        "UPDATE messages SET scheduled_at=?,send_state=? WHERE id=?",
        params![
            scheduled_at,
            if folder == "scheduled" { "queued" } else { "" },
            id
        ],
    )?;
    save_mime(db, id, Some(html), None, Some(&[]))?;
    harvest_contacts(db, owner, &[to, cc, bcc]);
    if folder == "draft" {
        queue_change(db, id, "replace_draft", json!({}))?;
    }
    Ok(id)
}

fn load_files(db: &Connection, mid: i64) -> Result<Vec<File>> {
    let mut stmt = db.prepare(
        "SELECT name,data,coalesce(mime,'') FROM attachments WHERE mid=? ORDER BY id",
    )?;
    let rows = stmt.query_map([mid], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Vec<u8>>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Envía un borrador o mensaje programado ya guardado. Se usa tanto para el
/// envío inmediato como para deshacer/enviar más tarde.
pub fn send_stored(db: &Connection, id: i64) -> Result<Value> {
    let message = message_json(db, id)?;
    let owner = message["owner"].as_str().unwrap_or_default().to_owned();
    let to_raw = message["to"].as_str().unwrap_or_default();
    let cc_raw = message["cc"].as_str().unwrap_or_default();
    let bcc_raw = message["bcc"].as_str().unwrap_or_default();
    let (to_local, to_external) = parse_recipients(to_raw)?;
    let (cc_local, cc_external) = parse_recipients(cc_raw)?;
    let (bcc_local, bcc_external) = parse_recipients(bcc_raw)?;
    let total = to_local.len()
        + to_external.len()
        + cc_local.len()
        + cc_external.len()
        + bcc_local.len()
        + bcc_external.len();
    ensure!(
        (1..=100).contains(&total),
        "Indica entre 1 y 100 destinatarios entre Para, CC y CCO."
    );
    let files = load_files(db, id)?;
    let html = read_mime(db, &owner, id)?.flatten();
    let display = profile_value(db, &owner, "display_name");
    let mail = Mail {
        sender: &owner,
        sender_name: &display,
        to: to_raw,
        cc: cc_raw,
        bcc: bcc_raw,
        reply_to: message["reply_to"].as_str().unwrap_or_default(),
        subject: message["subject"].as_str().unwrap_or_default(),
        body: message["body"].as_str().unwrap_or_default(),
        html: html.as_deref(),
        files: &files,
        message_id: message["message_id"].as_str().unwrap_or_default(),
        in_reply_to: message["in_reply_to"].as_str().unwrap_or_default(),
        refs: message["refs"].as_str().unwrap_or_default(),
        ..Default::default()
    };
    db.execute(
        "UPDATE messages SET send_state='sending',send_attempts=send_attempts+1 WHERE id=?",
        [id],
    )?;
    let raw_result = if to_external.is_empty() && cc_external.is_empty() && bcc_external.is_empty() {
        mail.build(&to_external, &cc_external, &bcc_external)
            .map(|message| message.formatted())
            .or_else(|_| Ok(Vec::new()))
    } else {
        mail.smtp(&to_external, &cc_external, &bcc_external)
    };
    let raw = match raw_result {
        Ok(raw) => raw,
        Err(error) => {
            db.execute(
                "UPDATE messages SET folder='draft',send_state='error',scheduled_at='' WHERE id=?",
                [id],
            )?;
            return Err(error);
        }
    };
    // Entrega local después de que SMTP acepte el mensaje externo.
    let mut local_recipients = BTreeSet::new();
    local_recipients.extend(to_local);
    local_recipients.extend(cc_local);
    local_recipients.extend(bcc_local);
    for recipient in local_recipients {
        let copy = Mail {
            sender: &owner,
            sender_name: &display,
            to: to_raw,
            cc: cc_raw,
            bcc: "",
            reply_to: mail.reply_to,
            subject: mail.subject,
            body: mail.body,
            html: mail.html,
            files: &files,
            message_id: mail.message_id,
            in_reply_to: mail.in_reply_to,
            refs: mail.refs,
            ..Default::default()
        };
        let copy_id = copy.save(db, &recipient, "inbox", Utc::now(), false, true, "")?;
        save_mime(
            db,
            copy_id,
            html.clone(),
            None,
            (!raw.is_empty()).then_some(raw.as_slice()),
        )?;
        let _ = apply_rules(db, &recipient, copy_id);
    }
    db.execute(
        "UPDATE messages SET folder='sent',date=?,scheduled_at='',send_state='sent' WHERE id=?",
        params![Utc::now().to_rfc3339(), id],
    )?;
    if !raw.is_empty() {
        save_mime(db, id, html.clone(), None, Some(&raw))?;
    }
    queue_change(db, id, "append_sent", json!({}))?;
    if !mail.in_reply_to.is_empty() {
        db.execute(
            "UPDATE messages SET answered=1 WHERE owner=? AND message_id=?",
            params![owner, mail.in_reply_to],
        )?;
        if let Ok(original) = db.query_row(
            "SELECT id FROM messages WHERE owner=? AND message_id=? ORDER BY id LIMIT 1",
            params![owner, mail.in_reply_to],
            |r| r.get::<_, i64>(0),
        ) {
            queue_change(db, original, "flags", json!({"answered":true}))?;
        }
    }
    Ok(json!({"id":id,"sent":true}))
}

fn compose(db: &Connection, me: &str, obj: &Value, draft: bool) -> Result<Value> {
    let owner = obj["owner"].as_str().filter(|owner| !owner.is_empty()).unwrap_or(me);
    ensure!(owner != "*", "Elige una cuenta para redactar");
    ensure!(
        db.query_row("SELECT EXISTS(SELECT 1 FROM profiles WHERE email=?)", [owner], |r| {
            r.get::<_, bool>(0)
        })?,
        "Cuenta inexistente"
    );
    if draft {
        let id = save_composed(db, owner, obj, "draft", "")?;
        return Ok(json!({"id":id,"draft":true}));
    }
    let scheduled_at = obj["scheduled_at"].as_str().unwrap_or_default();
    let delay = obj["delay_seconds"].as_i64().unwrap_or_default();
    if !scheduled_at.is_empty() || delay > 0 {
        let when = if delay > 0 {
            (Utc::now() + chrono::Duration::seconds(delay.clamp(1, 30 * 24 * 3600)))
                .to_rfc3339()
        } else {
            let parsed = chrono::DateTime::parse_from_rfc3339(scheduled_at)
                .context("Fecha de envío no válida")?;
            ensure!(
                parsed.with_timezone(&Utc) > Utc::now(),
                "La fecha de envío debe estar en el futuro"
            );
            parsed.with_timezone(&Utc).to_rfc3339()
        };
        let id = save_composed(db, owner, obj, "scheduled", &when)?;
        return Ok(json!({"id":id,"scheduled":true,"scheduled_at":when}));
    }
    let id = save_composed(db, owner, obj, "draft", "")?;
    send_stored(db, id)
}

/// Procesa pospuestos y recordatorios. Los envíos programados se devuelven
/// para que el planificador los haga en segundo plano.
pub fn process_due(db: &Connection) -> Result<Value> {
    let now = Utc::now().to_rfc3339();
    let mut events = Vec::new();
    let snoozed = {
        let mut stmt = db.prepare(
            "SELECT id,owner,subject FROM messages WHERE folder='snoozed' AND snoozed_until<>'' AND snoozed_until<=?",
        )?;
        let rows = stmt.query_map([&now], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, owner, subject) in snoozed {
        db.execute(
            "UPDATE messages SET folder='inbox',snoozed_until='',unread=1 WHERE id=?",
            [id],
        )?;
        events.push(json!({"kind":"snooze","id":id,"owner":owner,"subject":subject}));
    }
    let reminders = {
        let mut stmt = db.prepare(
            "SELECT id,owner,subject,thread_key,date FROM messages WHERE reminder_at<>'' AND reminder_at<=? AND reminder_done=0",
        )?;
        let rows = stmt.query_map([&now], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, owner, subject, thread, date) in reminders {
        let replied: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE owner=? AND thread_key=? AND folder='inbox' AND date>?)",
            params![owner, thread, date],
            |r| r.get(0),
        )?;
        db.execute("UPDATE messages SET reminder_done=1 WHERE id=?", [id])?;
        if !replied {
            events.push(json!({"kind":"reminder","id":id,"owner":owner,"subject":subject}));
        }
    }
    let scheduled = {
        let mut stmt = db.prepare(
            "SELECT id FROM messages WHERE folder='scheduled' AND scheduled_at<>'' AND scheduled_at<=? AND send_state IN ('queued','error') ORDER BY scheduled_at LIMIT 20",
        )?;
        let rows = stmt.query_map([&now], |r| r.get::<_, i64>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    Ok(json!({"events":events,"scheduled":scheduled}))
}

fn attachment_preview(db: &Connection, me: &str, id: i64) -> Result<Value> {
    let (owner, (name, data, mime)) = attachment_any(db, id)?;
    ensure!(me == "*" || owner == me, "Adjunto de otra cuenta");
    let lower = name.to_ascii_lowercase();
    let kind = if mime.starts_with("image/") || lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image"
    } else if mime.starts_with("text/")
        || [
            ".txt", ".md", ".csv", ".tsv", ".json", ".log", ".xml", ".html", ".htm", ".ics",
        ]
        .iter()
        .any(|ext| lower.ends_with(ext))
    {
        "text"
    } else if lower.ends_with(".zip") || mime == "application/zip" {
        "zip"
    } else if lower.ends_with(".eml") {
        "eml"
    } else if lower.ends_with(".pdf") {
        "pdf"
    } else {
        "binary"
    };
    let mut preview = json!({
        "id":id,"name":name,"mime":mime,"size":data.len(),"kind":kind,
        "sha256":hex_sha256(&data)
    });
    match kind {
        "image" if data.len() <= 8 * 1024 * 1024 => {
            preview["data"] = json!(STANDARD.encode(&data));
        }
        "text" => {
            let text = String::from_utf8_lossy(&data[..data.len().min(200_000)]).into_owned();
            preview["text"] = json!(text);
        }
        "zip" => {
            let cursor = std::io::Cursor::new(data);
            if let Ok(mut archive) = zip::ZipArchive::new(cursor) {
                let mut entries = Vec::new();
                for index in 0..archive.len().min(200) {
                    if let Ok(file) = archive.by_index(index) {
                        entries.push(json!({"name":file.name(),"size":file.size(),
                                            "compressed":file.compressed_size()}));
                    }
                }
                preview["entries"] = json!(entries);
            }
        }
        "eml" => {
            if let Ok(decoded) = decode_message(&owner, &data) {
                preview["text"] = json!(format!(
                    "De: {}\nPara: {}\nAsunto: {}\n\n{}",
                    decoded.key.sender, decoded.key.to, decoded.key.subject, decoded.body
                ));
            }
        }
        "pdf" => {
            preview["text"] = json!(
                "Vista previa segura: Brisa no ejecuta el PDF. Comprueba el remitente antes de guardarlo y abrirlo con tu lector."
            );
        }
        _ => {}
    }
    Ok(preview)
}

fn hex_sha256(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn crud(db: &Connection, me: &str, path: &str, obj: &Value) -> Result<Value> {
    let owner = obj["owner"].as_str().filter(|owner| !owner.is_empty()).unwrap_or(me);
    ensure!(owner != "*", "Elige una cuenta concreta");
    match path {
        "/api/mail-settings" => {
            for key in ["notifications", "tray", "close_to_tray", "threads", "unified"] {
                if let Some(value) = obj[key].as_bool() {
                    set_setting(db, owner, key, if value { "1" } else { "0" })?;
                }
            }
            if let Some(value) = obj["undo_seconds"].as_i64() {
                set_setting(db, owner, "undo_seconds", &value.clamp(0, 120).to_string())?;
            }
            for column in ["display_name", "signature", "reply_to"] {
                if let Some(value) = obj[column].as_str() {
                    let sql = format!("UPDATE profiles SET {column}=? WHERE email=?");
                    db.execute(&sql, params![value, owner])?;
                }
            }
            if obj["forget_credentials"] == true {
                crate::account::forget(db, owner)?;
            }
        }
        "/api/rules" => {
            if obj["delete"] == true {
                db.execute(
                    "DELETE FROM mail_rules WHERE id=? AND owner=?",
                    params![obj["id"].as_i64().unwrap_or_default(), owner],
                )?;
            } else if let Some(id) = obj["id"].as_i64().filter(|id| *id != 0) {
                db.execute(
                    "UPDATE mail_rules SET name=?,enabled=?,priority=?,field=?,operator=?,pattern=?,action=?,action_value=?,stop=? WHERE id=? AND owner=?",
                    params![
                        field(obj, "name", 200)?,
                        obj["enabled"].as_bool().unwrap_or(true),
                        obj["priority"].as_i64().unwrap_or(100),
                        field(obj, "field", 50)?,
                        field(obj, "operator", 50)?,
                        field(obj, "pattern", 1000)?,
                        field(obj, "action", 50)?,
                        field(obj, "action_value", 500)?,
                        obj["stop"].as_bool().unwrap_or(false),
                        id,
                        owner
                    ],
                )?;
            } else {
                db.execute(
                    "INSERT INTO mail_rules(owner,name,enabled,priority,field,operator,pattern,action,action_value,stop) VALUES(?,?,?,?,?,?,?,?,?,?)",
                    params![
                        owner,
                        field(obj, "name", 200)?,
                        obj["enabled"].as_bool().unwrap_or(true),
                        obj["priority"].as_i64().unwrap_or(100),
                        field(obj, "field", 50).unwrap_or("from"),
                        field(obj, "operator", 50).unwrap_or("contains"),
                        field(obj, "pattern", 1000)?,
                        field(obj, "action", 50).unwrap_or("label"),
                        field(obj, "action_value", 500)?,
                        obj["stop"].as_bool().unwrap_or(false)
                    ],
                )?;
            }
            if obj["apply_existing"] == true {
                let ids = {
                    let mut stmt =
                        db.prepare("SELECT id FROM messages WHERE owner=? AND folder='inbox'")?;
                    let rows = stmt.query_map([owner], |r| r.get::<_, i64>(0))?;
                    rows.collect::<rusqlite::Result<Vec<_>>>()?
                };
                for id in ids {
                    apply_rules(db, owner, id)?;
                }
            }
        }
        "/api/templates" => {
            if obj["delete"] == true {
                db.execute(
                    "DELETE FROM mail_templates WHERE id=? AND owner=?",
                    params![obj["id"].as_i64().unwrap_or_default(), owner],
                )?;
            } else if let Some(id) = obj["id"].as_i64().filter(|id| *id != 0) {
                db.execute(
                    "UPDATE mail_templates SET name=?,subject=?,body=? WHERE id=? AND owner=?",
                    params![
                        field(obj, "name", 200)?,
                        field(obj, "subject", 1024)?,
                        field(obj, "body", 100_000)?,
                        id,
                        owner
                    ],
                )?;
            } else {
                db.execute(
                    "INSERT INTO mail_templates(owner,name,subject,body) VALUES(?,?,?,?)",
                    params![
                        owner,
                        field(obj, "name", 200)?,
                        field(obj, "subject", 1024)?,
                        field(obj, "body", 100_000)?
                    ],
                )?;
            }
        }
        "/api/contacts" => {
            let email = field(obj, "email", 320)?.trim().to_ascii_lowercase();
            ensure!(email.contains('@'), "Contacto no válido");
            if obj["delete"] == true {
                db.execute(
                    "DELETE FROM contacts WHERE owner=? AND email=?",
                    params![owner, email],
                )?;
            } else {
                db.execute(
                    "INSERT INTO contacts(owner,email,name,favorite) VALUES(?,?,?,?) ON CONFLICT(owner,email) DO UPDATE SET name=excluded.name,favorite=excluded.favorite",
                    params![
                        owner,
                        email,
                        field(obj, "name", 200)?,
                        obj["favorite"].as_bool().unwrap_or(false)
                    ],
                )?;
            }
        }
        "/api/trusted" => {
            let sender = field(obj, "sender", 320)?.trim().to_ascii_lowercase();
            ensure!(!sender.is_empty(), "Remitente no válido");
            if obj["delete"] == true {
                db.execute(
                    "DELETE FROM trusted_senders WHERE owner=? AND sender=?",
                    params![owner, sender],
                )?;
            } else {
                db.execute(
                    "INSERT INTO trusted_senders(owner,sender,load_images) VALUES(?,?,?) ON CONFLICT(owner,sender) DO UPDATE SET load_images=excluded.load_images",
                    params![owner, sender, obj["load_images"].as_bool().unwrap_or(true)],
                )?;
            }
        }
        "/api/saved-searches" => {
            if obj["delete"] == true {
                db.execute(
                    "DELETE FROM saved_searches WHERE id=? AND owner=?",
                    params![obj["id"].as_i64().unwrap_or_default(), owner],
                )?;
            } else {
                db.execute(
                    "INSERT INTO saved_searches(owner,name,query) VALUES(?,?,?)",
                    params![owner, field(obj, "name", 200)?, field(obj, "query", 2000)?],
                )?;
            }
        }
        "/api/folders" => {
            let action = field(obj, "action", 50)?;
            let remote = field(obj, "remote", 1000)?.trim();
            ensure!(!remote.is_empty(), "Nombre de carpeta no válido");
            match action {
                "create" => {
                    let local = format!("custom:{remote}");
                    db.execute(
                        "INSERT OR IGNORE INTO mail_folders(owner,remote_name,local_folder) VALUES(?,?,?)",
                        params![owner, remote, local],
                    )?;
                    enqueue(db, owner, None, "create_folder", json!({"remote":remote}))?;
                }
                "rename" => {
                    let new_remote = field(obj, "new_remote", 1000)?.trim();
                    ensure!(!new_remote.is_empty(), "Nuevo nombre no válido");
                    db.execute(
                        "UPDATE mail_folders SET remote_name=?,local_folder=? WHERE owner=? AND remote_name=?",
                        params![new_remote, format!("custom:{new_remote}"), owner, remote],
                    )?;
                    db.execute(
                        "UPDATE messages SET folder=?,remote_folder=? WHERE owner=? AND remote_folder=?",
                        params![format!("custom:{new_remote}"), new_remote, owner, remote],
                    )?;
                    enqueue(
                        db,
                        owner,
                        None,
                        "rename_folder",
                        json!({"remote":remote,"new_remote":new_remote}),
                    )?;
                }
                "delete" => {
                    ensure!(
                        !matches!(
                            remote.to_ascii_uppercase().as_str(),
                            "INBOX" | "SENT" | "DRAFTS" | "TRASH" | "JUNK" | "SPAM"
                        ),
                        "No se puede eliminar una carpeta del sistema"
                    );
                    db.execute(
                        "DELETE FROM mail_folders WHERE owner=? AND remote_name=?",
                        params![owner, remote],
                    )?;
                    enqueue(db, owner, None, "delete_folder", json!({"remote":remote}))?;
                }
                _ => bail!("Acción de carpeta desconocida"),
            }
        }
        _ => bail!("Ruta de correo desconocida"),
    }
    Ok(json!({"ok":true}))
}

pub fn address(raw: &str) -> Result<String> {
    let mut addr = raw.trim().to_ascii_lowercase();
    if !addr.contains('@') {
        addr.push_str("@local");
    }
    ensure!(
        addr.len() <= 254
            && (Regex::new(LOCAL)?.is_match(&addr)
                || (Regex::new(EXTERNAL)?.is_match(&addr)
                    && addr.parse::<lettre::Address>().is_ok())),
        "Revisa la dirección de correo."
    );
    Ok(addr)
}

pub fn handle(db: &Connection, path: &str, body: Option<&Value>) -> Result<Value> {
    if let ("/api/account", Some(obj)) = (path, body) {
        let raw = field(obj, "me", 1024)?;
        if raw == "*" {
            db.execute("INSERT OR REPLACE INTO active_profile VALUES(1,'*')", [])?;
            return Ok(json!({"me":"*"}));
        }
        let addr = address(raw)?;
        db.execute("INSERT OR IGNORE INTO profiles(email) VALUES(?)", [&addr])?;
        db.execute("INSERT OR REPLACE INTO active_profile VALUES(1,?)", [&addr])?;
        return Ok(json!({"me":addr}));
    }
    let me: String = db.query_row("SELECT me FROM active_profile WHERE id=1", [], |row| {
        row.get(0)
    })?;
    match (path, body) {
        ("/api/mail", None) => list(db, &me),
        ("/api/mail/due", None) => process_due(db),
        (_, None) if path.starts_with("/api/attachment-preview/") => {
            attachment_preview(db, &me, path["/api/attachment-preview/".len()..].parse()?)
        }
        (_, None) if path.starts_with("/api/attachment/") => {
            let id: i64 = path["/api/attachment/".len()..].parse()?;
            let (owner, (name, data, mime)) = attachment_any(db, id)?;
            ensure!(me == "*" || owner == me, "Adjunto de otra cuenta");
            Ok(json!({"name":name,"mime":mime,"data":STANDARD.encode(data)}))
        }
        (_, None) if path.starts_with("/api/message-eml/") => {
            let id: i64 = path["/api/message-eml/".len()..].parse()?;
            let message = message_json(db, id)?;
            let owner = message["owner"].as_str().unwrap_or_default();
            ensure!(me == "*" || owner == me, "Mensaje de otra cuenta");
            let raw = read_raw(db, owner, id)?.unwrap_or_else(|| {
                format!(
                    "From: {}\r\nTo: {}\r\nCc: {}\r\nSubject: {}\r\nDate: {}\r\nMessage-ID: <{}>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{}",
                    message["sender"].as_str().unwrap_or_default(),
                    message["to"].as_str().unwrap_or_default(),
                    message["cc"].as_str().unwrap_or_default(),
                    message["subject"].as_str().unwrap_or_default(),
                    message["date"].as_str().unwrap_or_default(),
                    message["message_id"].as_str().unwrap_or_default(),
                    message["body"].as_str().unwrap_or_default()
                )
                .into_bytes()
            });
            Ok(json!({"name":format!("{}.eml", message["subject"].as_str().unwrap_or("correo").replace(['/', '\\', ':'], "_")),
                      "data":STANDARD.encode(raw)}))
        }
        ("/api/update", Some(obj)) => update(db, &me, obj),
        ("/api/import", Some(obj)) => {
            ensure!(me != "*", "Elige una cuenta para importar");
            import_file(db, &me, obj)
        }
        ("/api/send" | "/api/draft", Some(obj)) => compose(db, &me, obj, path == "/api/draft"),
        (
            "/api/mail-settings" | "/api/rules" | "/api/templates" | "/api/contacts"
            | "/api/trusted" | "/api/saved-searches" | "/api/folders",
            Some(obj),
        ) => crud(db, &me, path, obj),
        _ => bail!("Ruta de correo desconocida."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_delivery() -> Result<()> {
        let db = Connection::open_in_memory()?;
        init(&db)?;
        init(&db)?;
        assert_eq!(
            db.query_row("SELECT count(*) FROM profiles", [], |r| r.get::<_, i64>(0))?,
            0
        );
        handle(&db, "/api/account", Some(&json!({"me":"hugo"})))?;
        assert_eq!(
            list(&db, "hugo@local")?["messages"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        let post = |path: &str, obj: Value| handle(&db, path, Some(&obj));
        let draft = post(
            "/api/draft",
            json!({"subject":"Hola","attachments":[{"name":"a.txt","data":"YQ=="}]}),
        )?;
        let aid = list(&db, "hugo@local")?["messages"][0]["attachments"][0]["id"].clone();
        post(
            "/api/send",
            json!({"id":draft["id"],"to":"alex@local, ALEX@local","attachments":[{"id":aid}]}),
        )?;
        post("/api/account", json!({"me":"alex"}))?;
        let inbox = handle(&db, "/api/mail", None)?;
        assert_eq!(inbox["messages"].as_array().unwrap().len(), 1);
        let msg = &inbox["messages"][0];
        let path = format!("/api/attachment/{}", msg["attachments"][0]["id"]);
        assert_eq!(handle(&db, &path, None)?["data"], "YQ==");
        post(
            "/api/update",
            json!({"ids":[msg["id"]],"folder":"archive","starred":true}),
        )?;
        let archived = list(&db, "alex@local")?;
        assert_eq!(archived["messages"][0]["folder"], "archive");
        assert_eq!(archived["messages"][0]["starred"], true);
        post("/api/account", json!({"me":"hugo"}))?;
        assert!(handle(&db, &path, None).is_err());
        Ok(())
    }
    #[test]
    fn eml_and_mbox() -> Result<()> {
        let db = Connection::open_in_memory()?;
        init(&db)?;
        let raw = "From: Alex <alex@example.com>\nSubject: Hola\nContent-Type: text/html; charset=UTF-8\n\n<p>Uno &amp; dos</p>\n";
        import_one(&db, "alex@local", raw.as_bytes())?;
        assert_eq!(list(&db, "alex@local")?["messages"][0]["body"], "Uno & dos");
        let mbox = format!("From x Wed Jul 10 08:04:32 2024\n{raw}\n").repeat(2);
        let imported = import_file(
            &db,
            "alex@local",
            &json!({"name":"ejemplo.mbox","data":STANDARD.encode(mbox)}),
        )?;
        assert_eq!(imported["count"], 2);
        assert!(import_one(&db, "alex@local", b"incorrecto").is_err());
        Ok(())
    }
}

#[test]
fn mime_roundtrip() -> Result<()> {
    let db = Connection::open_in_memory()?;
    init(&db)?;
    let raw=b"From: a@example.org\r\nContent-Type: multipart/related; boundary=BOUND\r\n\r\n--BOUND\r\nContent-Type: text/plain\r\n\r\nTexto\r\n--BOUND\r\nContent-Type: text/html\r\n\r\n<b>HTML</b><img src=\"cid:logo\">\r\n--BOUND\r\nContent-ID: <logo>\r\nContent-Type: image/png\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--BOUND--\r\n";
    import_one(&db, "me", raw)?;
    assert_eq!(list(&db, "me")?["messages"][0]["body"], "Texto");
    let html = read_mime(&db, "me", 1)?.unwrap().unwrap();
    assert!(html.contains("src=\"data:image/png;base64,iVBORw0KGgo=\""));
    assert_eq!(read_mime(&db, "other", 1)?, None);
    db.execute("DELETE FROM messages", [])?;
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM mail_mime", [], |r| r
            .get::<_, usize>(0))?,
        0
    );
    Ok(())
}

#[test]
fn separate_accounts_and_remove_local() -> Result<()> {
    let db=Connection::open_in_memory()?;
    init(&db)?;
    let raw=b"From: a@example.org\r\nSubject: Prueba\r\nDate: Tue, 15 Dec 2026 10:11:12 +0100\r\nContent-Type: text/html\r\n\r\n<b>Hola</b>";
    for owner in ["one@example.org","two@example.org"] {
        let mid=import_remote_message(&db,owner,raw,true,false,"","inbox",Some(("INBOX",1)),Some(9),"")?;
        assert!(read_mime(&db,owner,mid)?.flatten().unwrap().contains("Hola"));
        enqueue(&db,owner,Some(mid),"flags",json!({"starred":true}))?;
        enqueue(&db,owner,Some(mid),"flags",json!({"unread":false,"starred":null}))?;
        let p:String=db.query_row("SELECT payload FROM mail_outbox WHERE owner=?",[owner],|r|r.get(0))?;
        assert_eq!(serde_json::from_str::<Value>(&p)?["starred"],true);
    }
    assert!(crate::account::remove_local(&db,"one@example.org")?);
    assert_eq!(db.query_row("SELECT me FROM active_profile",[],|r|r.get::<_,String>(0))?,"two@example.org");
    assert_eq!(db.query_row("SELECT count(*) FROM mail_mime",[],|r|r.get::<_,i64>(0))?,1);
    assert!(!crate::account::remove_local(&db,"two@example.org")?);
    Ok(())
}

#[test]
fn empty_folder_scoped_snapshot() -> Result<()> {
    let db=Connection::open_in_memory()?;
    init(&db)?;
    db.execute_batch("INSERT INTO messages(id,owner,folder,remote_folder,remote_uid,remote_uidvalidity) VALUES
        (1,'a','trash','Trash',11,9),(2,'b','trash','Trash',12,9),(3,'a','spam','Spam',13,9),
        (4,'a','inbox','INBOX',14,9),(5,'a','trash','Trash',15,9),(6,'a','trash','Trash',16,8);
        INSERT INTO mail_folders(owner,remote_name,local_folder,uidvalidity) VALUES
        ('a','Trash','trash',9),('b','Trash','trash',9),('a','Spam','spam',9);")?;
    let result=update(&db,"a",&json!({"owner":"a","empty_folder":"trash","ids":[1,2,3,4,6]}))?;
    assert_eq!(result["count"],1);
    assert_eq!(db.query_row("SELECT count(*) FROM messages",[],|r|r.get::<_,i64>(0))?,5);
    assert!(update(&db,"a",&json!({"owner":"*","empty_folder":"trash","ids":[2]})).is_err());
    assert_eq!(update(&db,"*",&json!({"owner":"*","empty_folder":"spam","ids":[3]}))?["count"],1);
    assert_eq!(update(&db,"*",&json!({"owner":"*","empty_folder":"trash","ids":[2,3,5]}))?["count"],2);
    assert_eq!(db.query_row("SELECT count(*) FROM mail_outbox WHERE action='delete'",[],|r|r.get::<_,i64>(0))?,3);
    assert_eq!(db.query_row("SELECT folder FROM messages WHERE id=3",[],|r|r.get::<_,String>(0))?,"trash");
    Ok(())
}

#[test]
fn trash_before_search_index() -> Result<()> {
    let db=Connection::open_in_memory()?;
    db.execute_batch(r#"CREATE TABLE messages(id INTEGER PRIMARY KEY AUTOINCREMENT,owner TEXT,sender TEXT,"to" TEXT,subject TEXT,body TEXT,date TEXT,folder TEXT,starred INTEGER,unread INTEGER,label TEXT);
    INSERT INTO messages VALUES(1,'a','sender','a','test','legacy','2026','trash',0,0,'Importado');"#)?;
    init(&db)?;
    init(&db)?;
    assert_eq!(update(&db,"a",&json!({"owner":"a","empty_folder":"trash","ids":[1]}))?["count"],1);
    Ok(())
}

#[test]
fn permanent_delete_waits_for_trash_uid()->Result<()> {
    let db=Connection::open_in_memory()?;
    init(&db)?;
    db.execute_batch("INSERT INTO messages(id,owner,folder,label,remote_folder) VALUES
        (1,'a','trash','','Trash'),(2,'a','trash','Importado','');
        INSERT INTO mail_folders(owner,remote_name,local_folder,uidvalidity) VALUES('a','Trash','trash',7);")?;
    let request=json!({"permanent_delete":true,"ids":[1]});
    assert!(update(&db,"a",&request).is_err());
    update(&db,"a",&json!({"permanent_delete":true,"ids":[2]}))?;
    assert_eq!(db.query_row("SELECT count(*) FROM mail_outbox",[],|r|r.get::<_,usize>(0))?,0);
    db.execute("UPDATE messages SET remote_uid=8,remote_uidvalidity=7 WHERE id=1",[])?;
    update(&db,"a",&request)?;
    assert_eq!(db.query_row("SELECT json_extract(payload,'$.remote_uid') FROM mail_outbox WHERE action='delete'",[],|r|r.get::<_,usize>(0))?,8);
    Ok(())
}
