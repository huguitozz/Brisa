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
fn download(db: &Connection, me: &str) -> Result<Value> {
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
        match crate::mail::import_message(&point, me, &raw, unread, "") {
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
