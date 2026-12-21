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

type File = (String, Vec<u8>);
const LIMIT: usize = 25 * 1024 * 1024;
const LOCAL: &str = r"^[a-z0-9][a-z0-9._+-]{0,62}@local$";
const EXTERNAL: &str = r"^[a-zA-Z0-9_.+%-]+@(?:[a-zA-Z0-9-]+\.)+[a-zA-Z]{2,63}$";

struct Mail<'a> {
    sender: &'a str,
    to: &'a str,
    subject: &'a str,
    body: &'a str,
    files: &'a [File],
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
            r#"INSERT INTO messages(owner,sender,"to",subject,body,folder,date,starred,unread,label)
            VALUES(?,?,?,?,?,?,?,?,?,?)"#,
            params![
                owner,
                self.sender,
                self.to,
                self.subject,
                self.body,
                folder,
                date.to_rfc3339(),
                starred,
                unread,
                label
            ],
        )?;
        let mid = db.last_insert_rowid();
        for (name, data) in self.files {
            db.execute(
                "INSERT INTO attachments(mid,name,data) VALUES(?,?,?)",
                params![mid, name, data],
            )?;
        }
        Ok(mid)
    }
    fn smtp(&self, dest: &BTreeSet<&str>) -> Result<()> {
        let account = crate::setup::session(self.sender);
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
            "Para enviar fuera de @local, configura SMTP según mail.md."
        );
        ensure!(
            Regex::new(EXTERNAL)?.is_match(&sender),
            "Comprueba SMTP_FROM."
        );
        let mut builder = Message::builder()
            .from(sender.parse()?)
            .subject(self.subject);
        for address in dest {
            builder = builder.to(address.parse()?);
        }
        let mut multipart = MultiPart::mixed().singlepart(SinglePart::plain(self.body.to_string()));
        for (name, data) in self.files {
            multipart = multipart.singlepart(
                Attachment::new(name.replace(['\n', '\r'], ""))
                    .body(data.clone(), "application/octet-stream".parse()?),
            );
        }
        let message = builder.multipart(multipart)?;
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
            let credential = c.credential()?;
            if c.token.is_some() {
                transport = transport.authentication(vec![
                    lettre::transport::smtp::authentication::Mechanism::Xoauth2,
                ]);
            }
            transport = transport.credentials(Credentials::new(c.email, credential));
        } else if !user.is_empty() {
            transport = transport.credentials(Credentials::new(user, env("SMTP_PASSWORD")));
        }
        transport
            .port(port)
            .timeout(Some(std::time::Duration::from_secs(20)))
            .build()
            .send(&message)
            .context("Error SMTP. Comprueba los ajustes y la entrega antes de reintentar.")?;
        Ok(())
    }
}
fn env(key: &str) -> String {
    std::env::var(key).unwrap_or_default()
}
fn sender() -> String {
    let s = env("SMTP_FROM");
    if s.is_empty() { env("SMTP_USER") } else { s }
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
    db.query_row("SELECT a.name,a.data FROM attachments a JOIN messages m ON m.id=a.mid WHERE m.owner=? AND a.id=?",params![me,id],|row|Ok((row.get(0)?,row.get(1)?))).context("No se encuentra el adjunto.")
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
    import_message(db, me, raw, false, "Importado", None)
}
pub fn import_message(
    db: &Connection,
    me: &str,
    raw: &[u8],
    unread: bool,
    label: &str,
    origin: Option<(&str, u32)>,
) -> Result<()> {
    let msg = decode_message(me, raw)?;
    let mid = Mail {
        sender: &msg.key.sender,
        to: &msg.key.to,
        subject: &msg.key.subject,
        body: &msg.body,
        files: &msg.files,
    }
    .save(db, me, "inbox", msg.key.date, false, unread, label)?;
    save_mime(db, mid, msg.html, origin)
}

pub fn save_mime(
    db: &Connection,
    mid: i64,
    html: Option<String>,
    origin: Option<(&str, u32)>,
) -> Result<()> {
    db.execute(
        "INSERT INTO mail_mime(mid,html,source,uid) VALUES(?,?,?,?)",
        params![mid, html, origin.map(|o| o.0), origin.map(|o| o.1)],
    )?;
    Ok(())
}

pub fn read_mime(db: &Connection, me: &str, mid: i64) -> Result<Option<Option<String>>> {
    use rusqlite::OptionalExtension;
    Ok(db.query_row("SELECT html FROM mail_mime JOIN messages ON messages.id=mail_mime.mid WHERE mid=? AND owner=?",params![mid,me],|r|r.get(0)).optional()?)
}

#[derive(PartialEq)]
pub struct MessageKey {
    sender: String,
    to: String,
    subject: String,
    pub date: DateTime<Utc>,
}
impl MessageKey {
    pub fn from_headers(headers: &[mailparse::MailHeader<'_>], me: &str) -> Self {
        let get = |key: &str| headers.get_first_value(key);
        Self {
            sender: get("From").unwrap_or_else(|| "Desconocido".into()),
            to: get("To").unwrap_or_else(|| me.to_owned()),
            subject: get("Subject").unwrap_or_default(),
            date: get("Date")
                .and_then(|d| mailparse::dateparse(&d).ok())
                .and_then(|t| DateTime::from_timestamp(t, 0))
                .unwrap_or_else(Utc::now),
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
                subject,
                date: date.parse()?,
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

fn list(db: &Connection, me: &str) -> Result<Value> {
    let mut files = HashMap::<i64, Vec<Value>>::new();
    let mut stmt=db.prepare("SELECT a.mid,a.id,a.name,length(a.data) FROM attachments a JOIN messages m ON a.mid=m.id WHERE owner=?")?;
    let mut rows = stmt.query([me])?;
    while let Some(row) = rows.next()? {
        files.entry(row.get(0)?).or_default().push(json!({"id":row.get::<_,i64>(1)?,"name":row.get::<_,String>(2)?,"size":row.get::<_,i64>(3)?}));
    }
    let mut msgs = Vec::new();
    let mut stmt=db.prepare(r#"SELECT id,sender,"to",subject,body,date,folder,starred,unread,label FROM messages WHERE owner=? AND id NOT IN (SELECT mid FROM legacy_demo) ORDER BY date DESC,id DESC"#)?;
    let mut rows = stmt.query([me])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let text = |i: usize| row.get::<_, String>(i);
        msgs.push(json!({"id":id,"sender":text(1)?,"to":text(2)?,"subject":text(3)?,"body":text(4)?,"date":text(5)?,"folder":text(6)?,
           "starred":row.get::<_,bool>(7)?,"unread":row.get::<_,bool>(8)?,"label":text(9)?,"attachments":files.remove(&id).unwrap_or_default()}));
    }
    let accounts = db
        .prepare("SELECT email FROM profiles")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let smtp = crate::setup::session(me).is_some()
        || (!env("SMTP_HOST").is_empty()
            && !sender().is_empty()
            && (me.ends_with("@local") || sender().eq_ignore_ascii_case(me)));
    Ok(
        json!({"me":me,"imap":crate::imap::enabled(me),"smtp":smtp,"accounts":accounts,"messages":msgs}),
    )
}

fn update(db: &Connection, me: &str, obj: &Value) -> Result<Value> {
    let ids = obj["ids"].as_array().context("Selección no válida.")?;
    let folder = obj["folder"].as_str();
    if let Some(f) = folder {
        ensure!(
            matches!(f, "inbox" | "sent" | "archive" | "draft" | "trash"),
            "Carpeta no válida."
        );
    }
    let label = if obj.get("label").is_some() {
        Some(field(obj, "label", 100)?)
    } else {
        None
    };
    let mut stmt=db.prepare("UPDATE messages SET folder=coalesce(?,folder),starred=coalesce(?,starred),unread=coalesce(?,unread),label=coalesce(?,label) WHERE owner=? AND id=?")?;
    for id in ids {
        stmt.execute(params![
            folder,
            obj["starred"].as_bool(),
            obj["unread"].as_bool(),
            label,
            me,
            id.as_i64().context("Identificador no válido.")?
        ])?;
    }
    Ok(json!({"ok":true}))
}

fn compose(db: &Connection, me: &str, obj: &Value, draft: bool) -> Result<Value> {
    let subject = field(obj, "subject", 1024)?;
    ensure!(
        !subject.contains(['\n', '\r']),
        "El asunto debe ocupar una sola línea."
    );
    let to = field(obj, "to", 4096)?.trim();
    let body = field(obj, "body", 5_000_000)?;
    let mut files = vec![];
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
            )
        } else {
            attachment(db, me, item["id"].as_i64().context("Adjunto no válido.")?)?
        };
        total += file.1.len();
        ensure!(total <= LIMIT, "Los adjuntos superan los 25 MB.");
        files.push(file);
    }
    let mail = Mail {
        sender: me,
        to,
        body,
        subject,
        files: &files,
    };
    let mut external = BTreeSet::new();
    let mut local = BTreeSet::new();
    if !draft {
        let local_re = Regex::new(LOCAL)?;
        let external_re = Regex::new(EXTERNAL)?;
        for addr in to
            .split([',', ';'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let lower = addr.to_ascii_lowercase();
            if local_re.is_match(&lower) {
                local.insert(lower);
            } else {
                ensure!(
                    external_re.is_match(addr),
                    "Comprueba las direcciones de correo."
                );
                external.insert(addr);
            }
        }
        ensure!(
            (1..=50).contains(&(local.len() + external.len())),
            "Indica entre 1 y 50 destinatarios."
        );
    }
    if let Some(id) = obj["id"].as_i64().filter(|id| *id != 0) {
        ensure!(
            db.execute(
                "DELETE FROM messages WHERE owner=? AND id=? AND folder='draft'",
                params![me, id]
            )? == 1,
            "Borrador inexistente o ya enviado."
        );
    }
    for addr in local {
        mail.save(db, &addr, "inbox", Utc::now(), false, true, "")?;
    }
    let id = mail.save(
        db,
        me,
        if draft { "draft" } else { "sent" },
        Utc::now(),
        false,
        false,
        "",
    )?;
    if !external.is_empty() {
        mail.smtp(&external)?;
    }
    Ok(json!({"id":id}))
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
        let addr = address(field(obj, "me", 1024)?)?;
        db.execute("INSERT OR IGNORE INTO profiles VALUES(?)", [&addr])?;
        db.execute("INSERT OR REPLACE INTO active_profile VALUES(1,?)", [&addr])?;
        return Ok(json!({"me":addr}));
    }
    let me: String = db.query_row("SELECT me FROM active_profile WHERE id=1", [], |row| {
        row.get(0)
    })?;
    match (path, body) {
        ("/api/mail", None) => list(db, &me),
        (_, None) if path.starts_with("/api/attachment/") => {
            let (name, data) = attachment(db, &me, path["/api/attachment/".len()..].parse()?)?;
            Ok(json!({"name":name,"data":STANDARD.encode(data)}))
        }
        ("/api/update", Some(obj)) => update(db, &me, obj),
        ("/api/import", Some(obj)) => import_file(db, &me, obj),
        ("/api/send" | "/api/draft", Some(obj)) => compose(db, &me, obj, path == "/api/draft"),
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
