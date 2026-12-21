//! Descarga automática de INBOX en modo de solo lectura.
use anyhow::{Context, Result, anyhow, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

use std::env;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::time::Duration;

static SYNC: Mutex<()> = Mutex::new(());
const TIMEOUT: Duration = Duration::from_secs(20);
const LIMIT: usize = 12 * 1024 * 1024;
type Batch = Vec<(u32, Option<(Vec<u8>, bool)>)>;

struct Bearer<'a>(&'a str, &'a str);
impl ::imap::Authenticator for Bearer<'_> {
    type Response = String;
    fn process(&self, challenge: &[u8]) -> String {
        if challenge.is_empty() {
            format!("user={}\x01auth=Bearer {}\x01\x01", self.0, self.1)
        } else {
            String::new()
        }
    }
}
pub fn login(
    host: &str,
    port: u16,
    user: &str,
    password: &str,
    oauth: bool,
) -> Result<::imap::Session<native_tls::TlsStream<TcpStream>>> {
    ensure!(port != 0, "Puerto incorrecto");
    let tcp = (host, port)
        .to_socket_addrs()?
        .find_map(|addr| TcpStream::connect_timeout(&addr, TIMEOUT).ok())
        .context("Sin conexión IMAP")?;
    tcp.set_read_timeout(Some(TIMEOUT))?;
    tcp.set_write_timeout(Some(TIMEOUT))?;
    let tls = native_tls::TlsConnector::new()?
        .connect(host, tcp)
        .map_err(|_| anyhow!("Error TLS"))?;
    let mut client = ::imap::Client::new(tls);
    client.read_greeting()?;
    if oauth {
        client.authenticate("XOAUTH2", &Bearer(user, password))
    } else {
        client.login(user, password)
    }
    .map_err(|_| anyhow!("El servidor rechazó el acceso."))
}

pub fn enabled(me: &str) -> bool {
    if crate::setup::session(me).is_some() {
        return true;
    }
    let local = env::var("IMAP_LOCAL")
        .or_else(|_| env::var("IMAP_USER"))
        .unwrap_or_default();
    me == local.trim().to_lowercase()
        && ["IMAP_HOST", "IMAP_USER", "IMAP_PASSWORD"]
            .iter()
            .all(|key| env::var(key).is_ok_and(|s| !s.is_empty()))
}

const INITIAL: usize = 100;

// La marca se registra aun con INBOX vacío. Una cola durable evita perder
// mensajes si el programa se cierra durante la primera descarga.
fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS imap_seen(source TEXT,uid INTEGER,PRIMARY KEY(source,uid));
 CREATE TABLE IF NOT EXISTS imap_cursor(source TEXT PRIMARY KEY,highest INTEGER NOT NULL);
 CREATE TABLE IF NOT EXISTS imap_pending(source TEXT,uid INTEGER,PRIMARY KEY(source,uid));",
    )?;
    Ok(())
}
fn cursor(db: &Connection, source: &str) -> Result<Option<u32>> {
    // Al actualizar desde 1.1, conservar el UID más reciente ya procesado.
    Ok(db.query_row("SELECT COALESCE((SELECT highest FROM imap_cursor WHERE source=?1), (SELECT max(uid) FROM imap_seen WHERE source=?1))",[source],|r|r.get(0))?)
}
fn enqueue(db: &Connection, source: &str, mut ids: Vec<u32>) -> Result<Vec<u32>> {
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids.dedup();
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    let prev = cursor(&tx, source)?;
    let high = prev.unwrap_or(0);
    ids.retain(|v| *v > high);
    if prev.is_none() {
        ids.truncate(INITIAL);
    }
    tx.execute(
        "INSERT OR REPLACE INTO imap_cursor VALUES(?,?)",
        params![source, ids.first().copied().unwrap_or(high)],
    )?;
    {
        let mut add = tx.prepare("INSERT OR IGNORE INTO imap_pending VALUES(?,?)")?;
        for id in ids {
            add.execute(params![source, id])?;
        }
    }
    let queue = {
        let mut stmt =
            tx.prepare("SELECT uid FROM imap_pending WHERE source=? ORDER BY uid DESC")?;
        stmt.query_map([source], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<u32>>>()?
    };
    tx.commit()?;
    Ok(queue)
}
fn connect(me: &str) -> Result<(::imap::Session<native_tls::TlsStream<TcpStream>>, String)> {
    let (host, user, password, port, oauth) = if let Some(c) = crate::setup::session(me) {
        {
            let secret = c.credential()?;
            (c.imap, c.imap_user, secret, 993u16, c.token.is_some())
        }
    } else {
        (
            env::var("IMAP_HOST")?.to_lowercase(),
            env::var("IMAP_USER")?,
            env::var("IMAP_PASSWORD")?,
            env::var("IMAP_PORT")
                .unwrap_or_else(|_| "993".into())
                .parse::<u16>()?,
            false,
        )
    };
    let mut session = login(&host, port, &user, &password, oauth)?;
    let validity = session
        .examine("INBOX")?
        .uid_validity
        .context("Falta UIDVALIDITY.")?;
    let source = format!(
        "[{}, {}, {port}, {}, {validity}]",
        json!(me),
        json!(host),
        json!(user)
    );
    Ok((session, source))
}

fn download(db: &Connection, me: &str) -> Result<Value> {
    let (mut session, source) = connect(me)?;
    let search = match cursor(db, &source)? {
        Some(uid) => format!("UID {}:*", uid.saturating_add(1)),
        None => "ALL".to_owned(),
    };
    let ids = enqueue(
        db,
        &source,
        session.uid_search(search)?.into_iter().collect(),
    )?;
    let (mut count, mut skipped) = (0u64, 0u64);
    let mut pending = Vec::new();
    let mut total = 0;
    let query = format!("(UID FLAGS BODY.PEEK[]<0.{}>)", LIMIT + 1);
    for uid in ids {
        let response = session.uid_fetch(uid.to_string(), &query)?;
        let Some((raw, unread)) = response.iter().find(|f| f.uid == Some(uid)).and_then(|f| {
            f.body()
                .map(|b| (b, !f.flags().contains(&::imap::types::Flag::Seen)))
        }) else {
            // Ha desaparecido entre SEARCH y FETCH.
            db.execute(
                "DELETE FROM imap_pending WHERE source=? AND uid=?",
                params![source, uid],
            )?;
            continue;
        };
        if raw.len() > LIMIT {
            pending.push((uid, None));
        } else {
            total += raw.len();
            pending.push((uid, Some((raw.to_vec(), unread))));
        }
        if pending.len() >= 25 || total >= 2 * LIMIT {
            let done = store(db, me, &source, std::mem::take(&mut pending))?;
            count += done["count"].as_u64().unwrap_or(0);
            skipped += done["skipped"].as_u64().unwrap_or(0);
            total = 0;
        }
    }
    let _ = session.logout();
    let done = store(db, me, &source, pending)?;
    count += done["count"].as_u64().unwrap_or(0);
    skipped += done["skipped"].as_u64().unwrap_or(0);
    Ok(json!({"count":count,"skipped":skipped}))
}

fn store(db: &Connection, me: &str, source: &str, pending: Batch) -> Result<Value> {
    let mut tx = db.unchecked_transaction()?;
    let (mut count, mut skipped) = (0, 0);
    for (uid, data) in pending.into_iter().rev() {
        tx.execute(
            "DELETE FROM imap_pending WHERE source=? AND uid=?",
            params![source, uid],
        )?;
        if tx.execute(
            "INSERT OR IGNORE INTO imap_seen(source,uid) VALUES (?,?)",
            params![source, uid],
        )? == 0
        {
            continue;
        }
        let Some((raw, unread)) = data else {
            skipped += 1;
            continue;
        };
        let point = tx.savepoint()?;
        match crate::mail::import_message(&point, me, &raw, unread, "", Some((source, uid))) {
            Ok(()) => {
                point.commit()?;
                count += 1;
            }
            Err(err) if err.is::<rusqlite::Error>() => return Err(err),
            Err(_) => {
                // Descartar solo el mensaje malformado y conservar el UID.
                point.finish()?;
                skipped += 1;
            }
        }
    }
    tx.commit()?;
    Ok(json!({"count": count, "skipped": skipped}))
}

pub fn sync(db: &Connection, me: &str) -> Result<Value> {
    ensure!(enabled(&me), "IMAP no está configurado para este buzón.");
    let _guard = SYNC
        .try_lock()
        .map_err(|_| anyhow!("Ya hay una descarga IMAP en curso."))?;
    schema(db)?;
    download(db, me)
        .map_err(|_| anyhow!("Error IMAP. Comprueba conexión, servidor, puerto y credenciales."))
}

#[test]
fn lote_sin_red() -> Result<()> {
    let db = Connection::open_in_memory()?;
    crate::mail::init(&db)?;
    schema(&db)?;
    let data = vec![
        (3, None),
        (2, Some((b"sin cabeceras".to_vec(), false))),
        (
            1,
            Some((
                b"From: a@example.org\r\nSubject: Prueba\r\n\r\nTexto".to_vec(),
                true,
            )),
        ),
    ];
    assert_eq!(
        store(&db, "hugo@local", "A", data.clone())?,
        json!({"count":1,"skipped":2})
    );
    assert_eq!(
        store(&db, "hugo@local", "A", data.clone())?,
        json!({"count":0,"skipped":0})
    );
    assert_eq!(
        store(&db, "hugo@local", "B", data)?,
        json!({"count":1,"skipped":2})
    );
    Ok(())
}

#[test]
fn ultimos_cien_y_solo_nuevos() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("prueba.sqlite");
    let db = Connection::open(&path)?;
    schema(&db)?;
    let queue = enqueue(&db, "A", (1..=370).collect())?;
    assert_eq!(queue, (271..=370).rev().collect::<Vec<_>>());
    store(
        &db,
        "test@local",
        "A",
        queue[..25].iter().map(|u| (*u, None)).collect(),
    )?;
    drop(db);
    let db = Connection::open(path)?;
    assert_eq!(enqueue(&db, "A", vec![])?, queue[25..]);
    store(
        &db,
        "test@local",
        "A",
        queue[25..].iter().map(|u| (*u, None)).collect(),
    )?;
    assert!(enqueue(&db, "A", (1..=370).collect())?.is_empty());
    assert_eq!(
        enqueue(&db, "A", (370..=505).collect())?,
        (371..=505).rev().collect::<Vec<_>>()
    );
    assert!(enqueue(&db, "B", vec![])?.is_empty());
    assert_eq!(enqueue(&db, "B", (1..=152).collect())?.len(), 152);
    db.execute("INSERT INTO imap_seen VALUES('vieja',930)", [])?;
    assert_eq!(enqueue(&db, "vieja", vec![928, 930, 932])?, vec![932]);
    Ok(())
}

// Las versiones antiguas registraban qué UIDs habían visto pero no su fila.
// Comparar primero cabeceras, después el texto local, sin mover el cursor.
pub fn recover(path: &str, me: &str, mid: i64) -> Result<bool> {
    use crate::mail::MessageKey;
    ensure!(enabled(me), "Conecta la cuenta primero.");
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let (key, _) = MessageKey::legacy(&db, me, mid)?;
    let (mut session, source) = connect(me)?;
    let start = key.date - chrono::Duration::days(1);
    let end = key.date + chrono::Duration::days(2);
    let found = session.uid_search(format!(
        "SENTSINCE {} SENTBEFORE {}",
        start.format("%d-%b-%Y"),
        end.format("%d-%b-%Y")
    ))?;
    let mut ids = Vec::new();
    let mut known =
        db.prepare("SELECT EXISTS(SELECT 1 FROM imap_seen WHERE source=? AND uid=?)")?;
    for uid in found {
        if known.query_row(params![source, uid], |r| r.get::<_, bool>(0))? {
            ids.push(uid);
        }
    }
    ensure!(ids.len() <= 1000, "Demasiados candidatos.");
    let mut candidate = None;
    for chunk in ids.chunks(32) {
        let set = chunk
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let rows = session.uid_fetch(set, "(UID BODY.PEEK[HEADER]<0.32769>)")?;
        for row in rows.iter() {
            let Some(uid) = row.uid.filter(|uid| chunk.contains(uid)) else {
                continue;
            };
            let header = row.header().context("Faltan cabeceras")?;
            ensure!(header.len() <= 32768, "Cabecera demasiado extensa");
            let (headers, _) = mailparse::parse_headers(header)?;
            if MessageKey::from_headers(&headers, me) == key {
                ensure!(candidate.is_none(), "Coincidencia ambigua");
                candidate = Some(uid);
            }
        }
    }
    let uid = candidate.context("No hay coincidencia")?;
    let rows = session.uid_fetch(
        uid.to_string(),
        format!("(UID BODY.PEEK[]<0.{}>)", LIMIT + 1),
    )?;
    let raw = rows
        .iter()
        .find(|f| f.uid == Some(uid))
        .and_then(|f| f.body())
        .context("Sin mensaje")?;
    ensure!(raw.len() <= LIMIT, "Mensaje demasiado grande");
    let result = restore_mime(&db, me, mid, &source, uid, raw);
    let _ = session.logout();
    result
}
fn restore_mime(
    db: &Connection,
    me: &str,
    mid: i64,
    source: &str,
    uid: u32,
    raw: &[u8],
) -> Result<bool> {
    let msg = crate::mail::decode_message(me, raw)?;
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    let (key, body) = crate::mail::MessageKey::legacy(&tx, me, mid)?;
    ensure!(
        key == msg.key && body == msg.body,
        "Los datos no coinciden."
    );
    ensure!(
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM imap_seen WHERE source=? AND uid=?)",
            params![source, uid],
            |r| r.get::<_, bool>(0)
        )?,
        "UID desconocido"
    );
    let rich = msg.html.is_some();
    crate::mail::save_mime(&tx, mid, msg.html, Some((source, uid)))?;
    tx.commit()?;
    Ok(rich)
}
#[test]
fn recover_only_matching_message() -> Result<()> {
    let db = Connection::open_in_memory()?;
    crate::mail::init(&db)?;
    schema(&db)?;
    let raw=b"From: a@example.org\r\nSubject: Prueba\r\nDate: Tue, 15 Dec 2026 10:11:12 +0100\r\nContent-Type: text/html\r\n\r\n<b>Hola</b>";
    store(&db, "me", "A", vec![(3, Some((raw.to_vec(), true)))])?;
    db.execute("DELETE FROM mail_mime", [])?;
    assert!(restore_mime(&db, "me", 1, "A", 4, raw).is_err());
    let mut wrong = raw.to_vec();
    wrong.extend(b"otro");
    assert!(restore_mime(&db, "me", 1, "A", 3, &wrong).is_err());
    assert!(restore_mime(&db, "me", 1, "A", 3, raw)?);
    assert!(restore_mime(&db, "me", 1, "A", 3, raw).is_err());
    assert_eq!(
        db.query_row("SELECT count(*) FROM messages WHERE unread=1", [], |r| {
            r.get::<_, usize>(0)
        })?,
        1
    );
    Ok(())
}
