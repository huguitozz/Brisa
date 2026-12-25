//! Sincronización IMAP bidireccional de carpetas, banderas y cola de salida.
use anyhow::{Context, Result, anyhow, bail, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

use std::collections::{HashMap, HashSet};
use std::env;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::time::Duration;

static SYNC: Mutex<()> = Mutex::new(());
const TIMEOUT: Duration = Duration::from_secs(20);
const LIMIT: usize = 12 * 1024 * 1024;
type Batch = Vec<(u32, Option<(Vec<u8>, bool)>)>;

pub fn login(
    host: &str,
    port: u16,
    user: &str,
    password: &str,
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
    client
        .login(user, password)
        .map_err(|_| anyhow!("El servidor rechazó el acceso."))
}

struct Xoauth2 {
    user: String,
    token: String,
}
impl ::imap::Authenticator for Xoauth2 {
    type Response = String;
    fn process(&self, _challenge: &[u8]) -> Self::Response {
        format!(
            "user={}\u{1}auth=Bearer {}\u{1}\u{1}",
            self.user, self.token
        )
    }
}

#[derive(Debug)]
pub struct NetworkUnavailable;
impl std::fmt::Display for NetworkUnavailable {
    fn fmt(&self, f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
        f.write_str("No hay conexión con el servidor IMAP")
    }
}
impl std::error::Error for NetworkUnavailable {}

pub fn login_account(
    account: &crate::setup::Account,
) -> Result<::imap::Session<native_tls::TlsStream<TcpStream>>> {
    let tcp = (account.imap.as_str(), 993)
        .to_socket_addrs().context(NetworkUnavailable)?
        .find_map(|addr| TcpStream::connect_timeout(&addr, TIMEOUT).ok())
        .context(NetworkUnavailable)?;
    tcp.set_read_timeout(Some(TIMEOUT))?;
    tcp.set_write_timeout(Some(TIMEOUT))?;
    let tls = native_tls::TlsConnector::new()?
        .connect(&account.imap, tcp)
        .map_err(|_| anyhow!("Error TLS"))?;
    let mut client = ::imap::Client::new(tls);
    client.read_greeting()?;
    if account.oauth() {
        let auth = Xoauth2 {
            user: account.email.clone(),
            token: account.access_token.clone(),
        };
        client
            .authenticate("XOAUTH2", &auth)
            .map_err(|_| anyhow!("El servidor rechazó OAuth. Vuelve a conectar la cuenta."))
    } else {
        client
            .login(&account.imap_user, &account.password)
            .map_err(|_| anyhow!("El servidor rechazó el acceso."))
    }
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
type Session = ::imap::Session<native_tls::TlsStream<TcpStream>>;

fn account_for(me: &str) -> Result<crate::setup::Account> {
    if let Some(mut account) = crate::setup::session(me) {
        crate::account::ensure_fresh(&mut account)?;
        return Ok(account);
    }
    ensure!(enabled(me), "IMAP no está configurado para este buzón.");
    Ok(crate::setup::Account {
        email: me.to_owned(),
        password: env::var("IMAP_PASSWORD")?,
        imap: env::var("IMAP_HOST")?.to_lowercase(),
        smtp: env::var("SMTP_HOST").unwrap_or_default(),
        port: env::var("SMTP_PORT")
            .unwrap_or_else(|_| "465".into())
            .parse()
            .unwrap_or(465),
        imap_user: env::var("IMAP_USER")?,
        auth_kind: "password".into(),
        ..Default::default()
    })
}

fn connect(me: &str) -> Result<(Session, String)> {
    // Compatibilidad con la recuperación de formato de versiones antiguas.
    let account = account_for(me)?;
    let mut session = login_account(&account)?;
    let validity = session
        .examine("INBOX")?
        .uid_validity
        .context("Falta UIDVALIDITY.")?;
    let source = format!(
        "[{}, {}, 993, {}, {validity}]",
        json!(me),
        json!(account.imap),
        json!(account.imap_user)
    );
    Ok((session, source))
}

#[derive(Clone, Debug, PartialEq)]
struct RemoteFolder {
    remote: String,
    local: String,
    delimiter: String,
    attributes: String,
    selectable: bool,

}

pub fn classify_folder(remote: &str, attributes: &str) -> String {
    let attrs = attributes.to_ascii_lowercase();
    if remote.eq_ignore_ascii_case("INBOX") || attrs.contains("\\inbox") {
        return "inbox".into();
    }
    if attrs.contains("\\sent") {
        return "sent".into();
    }
    if attrs.contains("\\drafts") {
        return "draft".into();
    }
    if attrs.contains("\\trash") {
        return "trash".into();
    }
    if attrs.contains("\\junk") {
        return "spam".into();
    }
    if attrs.contains("\\archive") {
        return "archive".into();
    }
    let lower = remote.to_ascii_lowercase();
    let leaf = lower
        .rsplit(['/', '.'])
        .next()
        .unwrap_or(&lower)
        .trim()
        .trim_matches(['[', ']']);
    let local = match leaf {
        "sent" | "sent items" | "sent mail" | "enviados" | "correos enviados" => "sent",
        "drafts" | "draft" | "borradores" => "draft",
        "trash" | "deleted" | "deleted items" | "papelera" | "eliminados" => "trash",
        "junk" | "spam" | "junk e-mail" | "correo no deseado" | "no deseado" => "spam",
        "archive" | "archives" | "archivados" | "archivo" => "archive",
        "inbox" | "bandeja de entrada" | "recibidos" => "inbox",
        _ => return format!("custom:{remote}"),
    };
    local.to_owned()
}

fn discover_folders(
    session: &mut Session,
    db: &Connection,
    me: &str,
) -> Result<Vec<RemoteFolder>> {
    let names = session.list(Some(""), Some("*"))?;
    let mut folders = Vec::new();
    for name in names.iter() {
        let remote = name.name().to_owned();
        let attributes = name
            .attributes()
            .iter()
            .map(|attr| format!("{attr:?}"))
            .collect::<Vec<_>>()
            .join(" ");
        let selectable = !name
            .attributes()
            .contains(&::imap::types::NameAttribute::NoSelect);
        let folder = RemoteFolder {
            local: classify_folder(&remote, &attributes),
            remote,
            delimiter: name.delimiter().unwrap_or_default().to_owned(),
            attributes,
            selectable,

        };
        db.execute(
            r#"INSERT INTO mail_folders(owner,remote_name,local_folder,delimiter,attributes)
               VALUES(?,?,?,?,?) ON CONFLICT(owner,remote_name) DO UPDATE SET
               local_folder=excluded.local_folder,delimiter=excluded.delimiter,
               attributes=excluded.attributes"#,
            params![me, folder.remote, folder.local, folder.delimiter, folder.attributes],
        )?;
        folders.push(folder);
    }
    if !folders.iter().any(|f| f.local == "inbox") {
        folders.insert(
            0,
            RemoteFolder {
                remote: "INBOX".into(),
                local: "inbox".into(),
                delimiter: String::new(),
                attributes: String::new(),
                selectable: true,

            },
        );
    }
    // Primero las carpetas del sistema; después las personalizadas.
    folders.sort_by_key(|folder| match folder.local.as_str() {
        "inbox" => 0,
        "sent" => 1,
        "draft" => 2,
        "archive" => 3,
        "spam" => 4,
        "trash" => 5,
        _ => 6,
    });
    folders.dedup_by(|a, b| a.remote == b.remote);
    
    Ok(folders)
}

fn flags_text(flags: &[::imap::types::Flag<'_>]) -> String {
    flags
        .iter()
        .map(|flag| flag.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

fn keyword_label(flags: &str) -> String {
    flags
        .split_whitespace()
        .find(|flag| !flag.starts_with('\\') && !flag.starts_with('$'))
        .unwrap_or_default()
        .replace('_', " ")
}

// Agrupar cuerpos pequeños sin multiplicar el límite de memoria por el tamaño del buzón.
fn body_batches(ids:&[u32], sizes:&HashMap<u32,u32>)->Vec<Vec<u32>> {
    let mut groups=Vec::new();
    let mut batch=Vec::new();
    let mut total=0;
    for &uid in ids {
        let bytes=sizes.get(&uid).copied().unwrap_or(LIMIT as u32) as usize;
        if !batch.is_empty() && (batch.len()>=16 || total+bytes>LIMIT) {
            groups.push(std::mem::take(&mut batch));
            total=0;
        }
        total+=bytes;
        batch.push(uid);
    }
    if !batch.is_empty(){groups.push(batch);}
    groups
}

fn uid_set(ids:&[u32])->String {
    ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

fn retire_unbound_deletes(db:&Connection,me:&str)->Result<usize>{
    // Versiones antiguas borraban la fila local antes de tener el UID de la papelera.
    // Conservar el registro, sin intentar identificar el destino solo por Message-ID.
    Ok(db.execute(r#"UPDATE mail_outbox AS o SET state='cancelled',last_error='Borrado sin referencia, no enviado'
        WHERE owner=? AND action='delete' AND state IN ('error','pending') AND json_valid(payload)
        AND coalesce(json_extract(payload,'$.remote_uid'),0)=0
        AND NOT EXISTS(SELECT 1 FROM messages WHERE id=o.message_id AND owner=o.owner)"#,[me])?)
}

fn sync_folder<T:std::io::Read+std::io::Write>(
    session: &mut ::imap::Session<T>,
    db: &Connection,
    me: &str,
    folder: &RemoteFolder,
    report: &mut Value,
) -> Result<()> {
    if !folder.selectable {
        return Ok(());
    }
    let mailbox = session.select(&folder.remote)?;
    let validity = mailbox.uid_validity.context("Falta UIDVALIDITY")?;
    let previous_validity: Option<i64> = db
        .query_row(
            "SELECT uidvalidity FROM mail_folders WHERE owner=? AND remote_name=?",
            params![me, folder.remote],
            |r| r.get(0),
        )
        .ok()
        .flatten();
    if previous_validity.is_some_and(|old| old != i64::from(validity)) {
        // UIDVALIDITY cambió: los UID antiguos ya no identifican mensajes.
        db.execute(
            "DELETE FROM messages WHERE owner=? AND remote_folder=? AND remote_uid IS NOT NULL",
            params![me, folder.remote],
        )?;
        db.execute(
            "UPDATE mail_folders SET highest_uid=0,partial=0 WHERE owner=? AND remote_name=?",
            params![me, folder.remote],
        )?;
    }
    // Para carpetas pequeñas, una sola consulta da altas, bajas, tamaños y banderas.
    let mut metadata=HashMap::new();
    let mut sizes=HashMap::new();
    let remote_uids: HashSet<u32> = if mailbox.exists==0 { HashSet::new() }
    else if mailbox.exists<=2500 {
        let rows=session.uid_fetch("1:*","(UID FLAGS RFC822.SIZE)")?;
        for f in rows.iter() {
            if let Some(uid)=f.uid {
                if let Some(size)=f.size {sizes.insert(uid,size);}
                metadata.insert(uid,flags_text(f.flags()));
            }
        }
        if metadata.len()==mailbox.exists as usize {metadata.keys().copied().collect()}
        else {session.uid_search("ALL")?}
    } else {session.uid_search("ALL")?};
    let known: HashMap<u32, i64> = {
        let mut stmt = db.prepare(
            "SELECT remote_uid,id FROM messages WHERE owner=? AND remote_folder=? AND remote_uid IS NOT NULL AND remote_uidvalidity=?",
        )?;
        let rows = stmt.query_map(params![me, folder.remote, validity], |r| {
            Ok((r.get::<_, u32>(0)?, r.get::<_, i64>(1)?))
        })?;
        rows.collect::<rusqlite::Result<HashMap<_, _>>>()?
    };
    // Borrados y movimientos hechos en otro cliente.
    for (uid, mid) in &known {
        if !remote_uids.contains(uid) {
            db.execute("DELETE FROM messages WHERE id=? AND owner=?", params![mid, me])?;
            report["changed"] = json!(report["changed"].as_u64().unwrap_or_default() + 1);
        }
    }
    // Reparar originales que faltan sin alterar las banderas del usuario.
    let missing = {
        let mut stmt=db.prepare("SELECT remote_uid,id FROM messages m WHERE owner=? AND remote_folder=? AND remote_uidvalidity=? AND remote_uid IS NOT NULL AND NOT EXISTS(SELECT 1 FROM mail_mime WHERE mid=m.id AND (html IS NOT NULL OR raw IS NOT NULL)) ORDER BY remote_uid DESC LIMIT 32")?;
        stmt.query_map(params![me,folder.remote,validity], |r| Ok((r.get::<_,u32>(0)?,r.get::<_,i64>(1)?)))?.collect::<rusqlite::Result<HashMap<_,_>>>()?
    };
    let mut repair:Vec<_>=missing.keys().copied().collect();
    repair.sort_unstable_by(|a,b|b.cmp(a));
    for batch in body_batches(&repair,&sizes) {
        let rows=session.uid_fetch(uid_set(&batch),format!("(UID BODY.PEEK[]<0.{}>)",LIMIT+1))?;
        for f in rows.iter() {
            let Some(mid)=f.uid.and_then(|uid|missing.get(&uid)) else {continue};
            if let Some(raw)=f.body().filter(|b|b.len()<=LIMIT) {
                if let Ok(msg)=crate::mail::decode_message(me,raw) {
                    crate::mail::save_mime(db,*mid,msg.html,None,Some(raw))?;
                    report["changed"]=json!(report["changed"].as_u64().unwrap_or_default()+1);
                }
            }
        }
    }
    // Banderas de mensajes ya conocidos, en lotes.
    let known_uids: Vec<u32> = known
        .keys()
        .copied()
        .filter(|uid| remote_uids.contains(uid))
        .collect();
    for chunk in known_uids.chunks(400) {
        let need:Vec<_>=chunk.iter().copied().filter(|uid|!metadata.contains_key(uid)).collect();
        if !need.is_empty() {
            for f in session.uid_fetch(uid_set(&need),"(UID FLAGS)")?.iter() {
                if let Some(uid)=f.uid {metadata.insert(uid,flags_text(f.flags()));}
            }
        }
        let tx=db.unchecked_transaction()?;
        for uid in chunk {
            let Some(flags)=metadata.get(uid) else {continue};
            let mid=known[uid];
            let label = keyword_label(&flags);
            tx.prepare_cached(
                r#"UPDATE messages SET unread=?,starred=?,answered=?,remote_flags=?,
                   label=CASE WHEN ?<>'' THEN ? ELSE label END,
                   folder=CASE WHEN folder IN ('snoozed','scheduled') THEN folder ELSE ? END
                   WHERE id=? AND owner=? AND (unread IS NOT ?1 OR starred IS NOT ?2
                   OR answered IS NOT ?3 OR remote_flags IS NOT ?4 OR (?5<>'' AND label IS NOT ?6)
                   OR (folder NOT IN ('snoozed','scheduled') AND folder IS NOT ?7))
                   AND NOT EXISTS(SELECT 1 FROM mail_outbox WHERE message_id=messages.id AND state IN ('pending','error'))"#)?.execute(
                params![
                    !flags.contains("\\Seen"),
                    flags.contains("\\Flagged"),
                    flags.contains("\\Answered"),
                    flags,
                    label,
                    label,
                    folder.local,
                    mid,
                    me
                ],
            )?;
        }
        tx.commit()?;
    }
    // Mensajes nuevos. La primera vez se traen los 100 más recientes por
    // carpeta; después, hasta 1000 nuevos por pasada, de más nuevo a más viejo.
    let mut new_uids: Vec<u32> = remote_uids
        .iter()
        .copied()
        .filter(|uid| !known.contains_key(uid))
        .collect();
    new_uids.sort_unstable_by(|a, b| b.cmp(a));
    let first_sync = previous_validity.is_none() && known.is_empty();
    let cap = if first_sync { 100 } else { 1000 };
    let partial = new_uids.len() > cap;
    new_uids.truncate(cap);
    let query = format!("(UID FLAGS BODY.PEEK[]<0.{}>)", LIMIT + 1);
    // En buzones grandes consultar tamaños solo de los nuevos antes de agrupar.
    if new_uids.len()>1 && sizes.is_empty() {
        for chunk in new_uids.chunks(400) {
            for f in session.uid_fetch(uid_set(chunk),"(UID RFC822.SIZE)")?.iter() {
                if let (Some(uid),Some(size))=(f.uid,f.size){sizes.insert(uid,size);}
            }
        }
    }
    for batch in body_batches(&new_uids,&sizes) {
        let fetches=session.uid_fetch(uid_set(&batch), &query)?;
        for uid in batch {
            let Some(fetch)=fetches.iter().find(|f| f.uid==Some(uid) && f.body().is_some()) else {continue};
            let flags = flags_text(fetch.flags());
            let unread = !flags.contains("\\Seen");
            let starred = flags.contains("\\Flagged");
            let label = keyword_label(&flags);
            let raw = fetch.body().unwrap_or_default();
            let owned;
            let raw = if raw.len() > LIMIT {
                report["skipped"] = json!(report["skipped"].as_u64().unwrap_or_default() + 1);
                let headers = session.uid_fetch(uid.to_string(), "(UID FLAGS BODY.PEEK[HEADER])")?;
                let header = headers
                    .iter()
                    .find(|f| f.uid == Some(uid))
                    .and_then(|f| f.header())
                    .unwrap_or_default();
                owned = [
                    header,
                    "\r\n[Mensaje demasiado grande para descargarlo completo en Brisa. Consúltalo en el servidor.]\r\n".as_bytes(),
                ]
                .concat();
                &owned
            } else {
                raw
            };
            let mid = match crate::mail::import_remote_message(
                db,
                me,
                raw,
                unread,
                starred,
                &label,
                &folder.local,
                Some((&folder.remote, uid)),
                Some(validity),
                &flags,
            ) {
                Ok(mid) => mid,
                Err(error) if error.is::<rusqlite::Error>() => return Err(error),
                Err(_) => {
                    report["skipped"] = json!(report["skipped"].as_u64().unwrap_or_default() + 1);
                    continue;
                }
            };
            report["changed"] = json!(report["changed"].as_u64().unwrap_or_default() + 1);
            if folder.local == "inbox" {
                let notify = crate::mail::apply_rules(db, me, mid).unwrap_or(true);
                if unread && notify {
                    report["count"] = json!(report["count"].as_u64().unwrap_or_default() + 1);
                    if let Ok((sender, subject)) = db.query_row(
                        "SELECT sender,subject FROM messages WHERE id=?",
                        [mid],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                    ) {
                        if let Some(items) = report["notifications"].as_array_mut() {
                            if items.len() < 10 {
                                items.push(json!({"id":mid,"owner":me,"sender":sender,"subject":subject}));
                            }
                        }
                    }
                }
            }
        }
    }
    db.execute(
        r#"INSERT INTO mail_folders(owner,remote_name,local_folder,delimiter,attributes,
           uidvalidity,uidnext,highest_uid,partial,last_sync) VALUES(?,?,?,?,?,?,?,?,?,?)
           ON CONFLICT(owner,remote_name) DO UPDATE SET local_folder=excluded.local_folder,
           uidvalidity=excluded.uidvalidity,uidnext=excluded.uidnext,
           highest_uid=excluded.highest_uid,partial=excluded.partial,last_sync=excluded.last_sync"#,
        params![
            me,
            folder.remote,
            folder.local,
            folder.delimiter,
            folder.attributes,
            validity,
            mailbox.uid_next,
            remote_uids.iter().max().copied().unwrap_or_default(),
            partial,
            chrono::Utc::now().to_rfc3339()
        ],
    )?;
    Ok(())
}

fn quote_mailbox(name: &str) -> String {
    format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
}

// imap 2.4.1 entrecomilla uid_mv, pero uid_copy escribe el argumento directamente.
fn transfer_uid<T: std::io::Read + std::io::Write>(
    session: &mut ::imap::Session<T>, uid: u32, remote: &str, can_move: bool,
) -> Result<()> {
    ensure!(!remote.is_empty() && !remote.contains(['\r','\n','\0']), "Nombre de carpeta inválido");
    if can_move {
        session.uid_mv(uid.to_string(), remote)?;
    } else {
        session.uid_copy(uid.to_string(), quote_mailbox(remote))?;
    }
    Ok(())
}

fn target_remote(
    session: &mut Session,
    db: &Connection,
    me: &str,
    target: &str,
) -> Result<String> {
    if let Some(remote) = target.strip_prefix("custom:") {
        return Ok(remote.to_owned());
    }
    if let Ok(remote) = db.query_row(
        "SELECT remote_name FROM mail_folders WHERE owner=? AND local_folder=? ORDER BY remote_name LIMIT 1",
        params![me, target],
        |r| r.get::<_, String>(0),
    ) {
        return Ok(remote);
    }
    let remote = match target {
        "inbox" => "INBOX",
        "sent" => "Sent",
        "draft" => "Drafts",
        "trash" => "Trash",
        "spam" => "Junk",
        "archive" => "Archive",
        _ => target,
    }
    .to_owned();
    if target != "inbox" {
        let _ = session.create(&remote);
        let _ = session.subscribe(&remote);
    }
    db.execute(
        "INSERT OR IGNORE INTO mail_folders(owner,remote_name,local_folder) VALUES(?,?,?)",
        params![me, remote, target],
    )?;
    Ok(remote)
}

fn payload_uid(payload: &Value) -> Result<u32> {
    payload["remote_uid"]
        .as_u64()
        .and_then(|uid| u32::try_from(uid).ok())
        .filter(|uid|*uid>0)
        .context("La operación no tiene UID remoto")
}

fn store_flag(
    session: &mut Session,
    uid: u32,
    add: bool,
    flag: &str,
) -> Result<()> {
    session.uid_store(
        uid.to_string(),
        format!("{}FLAGS.SILENT ({flag})", if add { "+" } else { "-" }),
    )?;
    Ok(())
}

fn expunge_uid(session: &mut Session, uid: u32, capabilities: &(bool, bool)) -> Result<()> {
    if capabilities.1 {
        session.uid_expunge(uid.to_string())?;
    } else {
        session.expunge()?;
    }
    Ok(())
}

fn raw_for_append(db: &Connection, owner: &str, mid: i64) -> Result<Vec<u8>> {
    if let Some(raw) = crate::mail::read_raw(db, owner, mid)? {
        if !raw.is_empty() {
            return Ok(raw);
        }
    }
    let (sender, to, cc, subject, body, date, message_id): (
        String,
        String,
        String,
        String,
        String,
        String,
        String,
    ) = db.query_row(
        r#"SELECT sender,"to",cc,subject,body,date,message_id FROM messages WHERE id=? AND owner=?"#,
        params![mid, owner],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        },
    )?;
    let mut raw = format!("From: {sender}\r\nTo: {to}\r\nCc: {cc}\r\nSubject: {subject}\r\nDate: {date}\r\nMessage-ID: <{message_id}>\r\nMIME-Version: 1.0\r\n").into_bytes();
    if let Some(html) = crate::mail::read_mime(db, owner, mid)?.flatten() {
        raw.extend(lettre::message::MultiPart::alternative_plain_html(body, html).formatted());
    } else {
        raw.extend(format!("Content-Type: text/plain; charset=utf-8\r\n\r\n{body}").as_bytes());
    }
    Ok(raw)
}

fn process_operation(
    session: &mut Session,
    db: &Connection,
    me: &str,
    action: &str,
    message_id: Option<i64>,
    payload: &Value,
    capabilities: &(bool, bool),
) -> Result<()> {
    match action {
        "create_folder" => {
            let remote = payload["remote"].as_str().context("Falta la carpeta")?;
            match session.create(remote) {
                Ok(()) => {}
                Err(error) if error.to_string().to_ascii_lowercase().contains("exist") => {}
                Err(error) => return Err(error.into()),
            }
            let _ = session.subscribe(remote);
        }
        "rename_folder" => {
            session.rename(
                payload["remote"].as_str().context("Falta la carpeta")?,
                payload["new_remote"].as_str().context("Falta el nuevo nombre")?,
            )?;
        }
        "delete_folder" => {
            session.delete(payload["remote"].as_str().context("Falta la carpeta")?)?;
        }
        "append_sent" | "replace_draft" => {
            let mid = message_id.context("Falta el mensaje")?;
            let target = if action == "append_sent" { "sent" } else { "draft" };
            let remote = target_remote(session, db, me, target)?;
            let raw = raw_for_append(db, me, mid)?;
            let flags: &[::imap::types::Flag<'_>] = if target == "draft" {
                &[::imap::types::Flag::Draft, ::imap::types::Flag::Seen]
            } else {
                &[::imap::types::Flag::Seen]
            };
            session.append_with_flags(&remote, raw, flags)?;
            if action == "replace_draft" {
                if let (Some(old_folder), Ok(old_uid)) = (
                    payload["remote_folder"].as_str().filter(|s| !s.is_empty()),
                    payload_uid(payload),
                ) {
                    if old_folder != remote || payload["remote_uid"].is_number() {
                        session.select(old_folder)?;
                        store_flag(session, old_uid, true, "\\Deleted")?;
                        expunge_uid(session, old_uid, capabilities)?;
                    }
                }
            }
            db.execute(
                "UPDATE messages SET remote_folder=?,remote_uid=NULL,remote_uidvalidity=NULL WHERE id=? AND owner=?",
                params![remote, mid, me],
            )?;
        }
        "flags" | "label" | "move" | "delete" => {
            let source = payload["remote_folder"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("El mensaje aún no está en el servidor")?;
            let uid = payload_uid(payload)?;
            let mailbox=session.select(source)?;
            if let Some(expected)=payload["remote_uidvalidity"].as_u64() {
                ensure!(mailbox.uid_validity.map(u64::from)==Some(expected),"La carpeta ha cambiado de identidad");
            }
            match action {
                "flags" => {
                    if let Some(unread) = payload["unread"].as_bool() {
                        store_flag(session, uid, !unread, "\\Seen")?;
                    }
                    if let Some(starred) = payload["starred"].as_bool() {
                        store_flag(session, uid, starred, "\\Flagged")?;
                    }
                    if payload["answered"] == true {
                        store_flag(session, uid, true, "\\Answered")?;
                    }
                }
                "label" => {
                    let label = payload["label"].as_str().unwrap_or_default();
                    let keyword: String = label
                        .chars()
                        .map(|c| if c.is_alphanumeric() { c } else { '_' })
                        .collect();
                    if !keyword.is_empty() {
                        store_flag(session, uid, true, &keyword)?;
                    }
                }
                "move" => {
                    let target = payload["target"].as_str().context("Falta el destino")?;
                    let remote = target_remote(session, db, me, target)?;
                    if remote != source {
                        transfer_uid(session, uid, &remote, capabilities.0)?;
                        if !capabilities.0 {
                            store_flag(session, uid, true, "\\Deleted")?;
                            expunge_uid(session, uid, capabilities)?;
                        }
                        if let Some(mid) = message_id {
                            db.execute(
                                "UPDATE messages SET remote_folder=?,remote_uid=NULL,remote_uidvalidity=NULL WHERE id=? AND owner=?",
                                params![remote, mid, me],
                            )?;
                        }
                    }
                }
                "delete" => {
                    ensure!(payload["bulk"]!=true || capabilities.1,"El servidor no permite borrar solo los mensajes seleccionados (UIDPLUS).");
                    store_flag(session, uid, true, "\\Deleted")?;
                    expunge_uid(session, uid, capabilities)?;
                }
                _ => unreachable!(),
            }
        }
        _ => bail!("Operación IMAP desconocida: {action}"),
    }
    Ok(())
}

// Solo resolver automáticamente movimientos locales o ya reflejados en destino.
fn settle_moves(db:&Connection,me:&str)->Result<usize>{
    let tx=db.unchecked_transaction()?;
    let n=tx.execute(r#"DELETE FROM mail_outbox AS o WHERE owner=? AND action='move'
        AND state IN ('error','pending') AND json_valid(payload)
        AND (json_extract(payload,'$.remote_uid') IS NULL OR coalesce(json_extract(payload,'$.remote_folder'),'')='')
        AND EXISTS(SELECT 1 FROM messages m WHERE m.owner=o.owner AND m.id=o.message_id AND
          ((m.label='Importado' AND m.remote_uid IS NULL AND coalesce(m.remote_folder,'')='')
          OR (m.remote_uid IS NOT NULL AND EXISTS(SELECT 1 FROM mail_folders f WHERE f.owner=m.owner
              AND f.remote_name=m.remote_folder AND f.uidvalidity=m.remote_uidvalidity AND f.local_folder=json_extract(o.payload,'$.target')))))"#,[me])?;
    tx.commit()?;
    Ok(n)
}

fn process_outbox(
    session: &mut Session,
    db: &Connection,
    me: &str,
    capabilities: &(bool, bool),
    report: &mut Value,
    before_download: bool,
) -> Result<()> {
    let retired=retire_unbound_deletes(db,me)?;
    if retired>0 {report["cancelled_deletes"]=json!(retired);}
    let settled=settle_moves(db,me)?+retired;
    report["changed"]=json!(report["changed"].as_u64().unwrap_or_default()+settled as u64);
    let now = chrono::Utc::now().to_rfc3339();
    let operations = {
        let mut stmt = db.prepare(
            "SELECT id,message_id,action,payload,attempts FROM mail_outbox WHERE owner=? AND state IN ('pending','error') AND (next_try='' OR next_try<=?) ORDER BY id LIMIT 100",
        )?;
        let rows = stmt.query_map(params![me, now], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, message_id, action, payload, attempts) in operations {
        let original=payload.clone();
        let mut payload: Value = serde_json::from_str(&payload).unwrap_or_else(|_| json!({}));
        if matches!(action.as_str(),"flags"|"move"|"label"|"delete") && (payload_uid(&payload).is_err() || payload["remote_folder"].as_str().unwrap_or_default().is_empty()) {
            if action=="delete" {
                db.execute("UPDATE mail_outbox SET state='cancelled',last_error='Falta la referencia original' WHERE id=? AND payload=?",params![id,original])?;
                report["cancelled_deletes"]=json!(report["cancelled_deletes"].as_u64().unwrap_or_default()+1);
                continue;
            }
            if before_download && action=="move" { continue; }
            if let Some(mid)=message_id {
                if let Ok((folder,uid,validity))=db.query_row("SELECT remote_folder,remote_uid,remote_uidvalidity FROM messages WHERE owner=? AND id=?",params![me,mid],|r|Ok((r.get::<_,String>(0)?,r.get::<_,u32>(1)?,r.get::<_,u32>(2)?))) {
                    payload["remote_folder"]=json!(folder);
                    payload["remote_uid"]=json!(uid);
                    payload["remote_uidvalidity"]=json!(validity);
                }
            }
        }
        if action=="move" && payload_uid(&payload).is_err() {
            if let Some(mid)=message_id {
                // Solo usar una copia unívoca de la carpeta de origen y la misma cuenta.
                let found=db.query_row(r#"SELECT r.remote_folder,r.remote_uid,r.remote_uidvalidity
                    FROM messages m JOIN messages r ON r.owner=m.owner AND r.id<>m.id
                    AND r.remote_folder=m.remote_folder AND r.remote_uid IS NOT NULL
                    AND r.message_id=m.message_id AND m.message_id<>'' AND r.sender=m.sender
                    AND r.subject=m.subject AND r.date=m.date AND r.body=m.body
                    WHERE m.id=? AND m.owner=? AND m.remote_folder<>'' GROUP BY m.id HAVING count(*)=1"#,
                    params![mid,me],|r|Ok((r.get::<_,String>(0)?,r.get::<_,u32>(1)?,r.get::<_,u32>(2)?)));
                if let Ok((folder,uid,validity))=found {
                    payload["remote_folder"]=json!(folder);
                    payload["remote_uid"]=json!(uid);
                    payload["remote_uidvalidity"]=json!(validity);
                }
            }
        }
        match process_operation(session, db, me, &action, message_id, &payload, capabilities) {
            Ok(()) => {
                db.execute("DELETE FROM mail_outbox WHERE id=? AND payload=?", params![id,original])?;
                report["changed"] = json!(report["changed"].as_u64().unwrap_or_default() + 1);
            }
            Err(error) => {
                let delay = [30, 120, 600, 1800, 3600]
                    .get(attempts.min(4) as usize)
                    .copied()
                    .unwrap_or(3600);
                db.execute(
                    "UPDATE mail_outbox SET state='error',attempts=attempts+1,next_try=?,last_error=?,updated=? WHERE id=? AND payload=?",
                    params![
                        (chrono::Utc::now() + chrono::Duration::seconds(delay)).to_rfc3339(),
                        error.to_string(),
                        chrono::Utc::now().to_rfc3339(),
                        id,original
                    ],
                )?;
                if let Some(errors) = report["errors"].as_array_mut() {
                    errors.push(json!(format!("{action}: {error}")));
                }
            }
        }
    }
    Ok(())
}

fn download(db: &Connection, me: &str, progress: &dyn Fn()) -> Result<Value> {
    let account = account_for(me)?;
    let mut session = login_account(&account)?;
    let capabilities = session
        .capabilities()
        .map(|caps| (caps.has_str("MOVE"), caps.has_str("UIDPLUS")))
        .unwrap_or_default();
    let mut report = json!({
        "count":0,"skipped":0,"changed":0,"notifications":[],"errors":[]
    });
    let folders = discover_folders(&mut session, db, me)?;
    // Antes de la descarga aplazar los movimientos sin origen hasta conocer los UID.
    // Primero se suben los cambios locales; después se reconcilia el servidor.
    process_outbox(&mut session, db, me, &capabilities, &mut report,true)?;
    if report["changed"]!=0 {progress();}
    for folder in &folders {
        if let Err(error) = sync_folder(&mut session, db, me, folder, &mut report) {
            if let Some(errors) = report["errors"].as_array_mut() {
                errors.push(json!(format!("{}: {error}", folder.remote)));
            }
        }
        if folder.local=="inbox" {progress();}
    }
    // Volver a intentar con las correspondencias obtenidas durante esta pasada.
    // Las reglas pueden haber generado movimientos durante la descarga.
    db.execute("UPDATE mail_outbox SET next_try='' WHERE owner=? AND state='error' AND action IN ('flags','move','label') AND json_valid(payload) AND json_extract(payload,'$.remote_uid') IS NULL AND EXISTS(SELECT 1 FROM messages m WHERE m.owner=? AND m.id=mail_outbox.message_id AND m.remote_uid IS NOT NULL)",params![me,me])?;
    process_outbox(&mut session, db, me, &capabilities, &mut report,false)?;
    let _ = session.logout();
    Ok(report)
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

pub fn sync(db: &Connection, me: &str,progress:&dyn Fn()) -> Result<Value> {
    ensure!(enabled(me), "IMAP no está configurado para este buzón.");
    let _guard = SYNC
        .try_lock()
        .map_err(|_| anyhow!("Ya hay una sincronización IMAP en curso."))?;
    schema(db)?;
    download(db, me,progress)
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
    crate::mail::save_mime(&tx, mid, msg.html, Some((source, uid)), Some(raw))?;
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

#[test]
fn pending_moves_are_scoped_and_cancellable() -> Result<()> {
    let db=Connection::open_in_memory()?;
    crate::mail::init(&db)?;
    db.execute_batch("INSERT INTO messages(id,owner,subject,label,remote_folder,remote_uid,remote_uidvalidity) VALUES
        (1,'a','Uno','','Trash',8,3),(2,'a','Dos','Importado','',NULL,NULL),(3,'a','Tres','','',NULL,NULL),(4,'b','Cuatro','Importado','',NULL,NULL);
        INSERT INTO mail_folders(owner,remote_name,local_folder,uidvalidity) VALUES('a','Trash','trash',3);")?;
    for mid in 1..=4 {
        crate::mail::enqueue(&db,if mid==4 {"b"}else{"a"},Some(mid),"move",json!({"target":"trash"}))?;
    }
    assert_eq!(settle_moves(&db,"a")?,2);
    assert_eq!(settle_moves(&db,"a")?,0);
    db.execute("UPDATE mail_outbox SET state='error' WHERE message_id=3",[])?;
    let item=db.query_row("SELECT id,owner,payload,updated FROM mail_outbox WHERE message_id=3",[],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"owner":r.get::<_,String>(1)?,"payload":r.get::<_,String>(2)?,"updated":r.get::<_,String>(3)?})))?;
    crate::mail::cancel_move(&db,&item)?;
    assert!(crate::mail::cancel_move(&db,&item).is_err());
    assert_eq!(db.query_row("SELECT count(*) FROM messages",[],|r|r.get::<_,i64>(0))?,4);
    assert_eq!(db.query_row("SELECT owner FROM mail_outbox",[],|r|r.get::<_,String>(0))?,"b");
    Ok(())
}

#[test]
fn gmail_trash_wire_commands() -> Result<()> {
    use std::io::{Read, Write, Cursor};
    use std::rc::Rc;
    use std::cell::RefCell;
    struct Wire(Cursor<Vec<u8>>, Rc<RefCell<Vec<u8>>>);
    impl Read for Wire {
        fn read(&mut self, buf:&mut [u8])->std::io::Result<usize>{self.0.read(buf)}
    }
    impl Write for Wire {
        fn write(&mut self, buf:&[u8])->std::io::Result<usize>{self.1.borrow_mut().write(buf)}
        fn flush(&mut self)->std::io::Result<()>{Ok(())}
    }
    let bytes=Rc::new(RefCell::new(Vec::new()));
    let wire=Wire(Cursor::new(b"a1 OK login\r\na2 OK moved\r\na3 OK copied\r\na4 NO failed\r\n".to_vec()),bytes.clone());
    let mut session=::imap::Client::new(wire).login("test","test").map_err(|(e,_)|e)?;
    transfer_uid(&mut session,12,"[Gmail]/Papelera",true)?;
    transfer_uid(&mut session,13,"[Gmail]/Correo no deseado",false)?;
    assert!(transfer_uid(&mut session,14,"[Gmail]/Papelera",true).is_err());
    let sent=String::from_utf8(bytes.borrow().clone())?;
    assert_eq!(sent.lines().nth(1),Some(r#"a2 UID MOVE 12 "[Gmail]/Papelera""#));
    assert_eq!(sent.lines().nth(2),Some(r#"a3 UID COPY 13 "[Gmail]/Correo no deseado""#));
    Ok(())
}

#[test]
fn unbound_delete_is_not_replayed()->Result<()> {
    let db=Connection::open_in_memory()?;
    crate::mail::init(&db)?;
    for (owner,uid) in [("a",None),("b",None),("a",Some(8))] {
        crate::mail::enqueue(&db,owner,Some(12),"delete",json!({"remote_folder":"Trash","remote_uid":uid}))?;
    }
    db.execute("UPDATE mail_outbox SET state='error',next_try='2099'",[])?;
    assert_eq!(retire_unbound_deletes(&db,"a")?,1);
    assert_eq!(retire_unbound_deletes(&db,"a")?,0);
    assert_eq!(db.query_row("SELECT count(*) FROM mail_outbox WHERE state='error'",[],|r|r.get::<_,usize>(0))?,2);
    Ok(())
}

#[test]
fn bounded_batches(){
    let ids:Vec<u32>=(1..=100).collect();
    let mut sizes:HashMap<u32,u32>=ids.iter().map(|&id|(id,1024)).collect();
    assert_eq!(body_batches(&ids,&sizes).len(),7);
    sizes.remove(&2);
    sizes.insert(4,20_000_000);
    let groups=body_batches(&ids,&sizes);
    assert_eq!(groups[1],vec![2]);
    assert_eq!(groups[3],vec![4]);
    assert_eq!(groups.concat(),ids);
}


#[test]
fn external_changes_and_batched_fetch()->Result<()> {
    use std::io::{Read, Write, Cursor};
    use std::rc::Rc;
    use std::cell::RefCell;
    struct Wire(Cursor<Vec<u8>>, Rc<RefCell<Vec<u8>>>);
    impl Read for Wire {
        fn read(&mut self, buf:&mut [u8])->std::io::Result<usize>{self.0.read(buf)}
    }
    impl Write for Wire {
        fn write(&mut self, buf:&[u8])->std::io::Result<usize>{self.1.borrow_mut().write(buf)}
        fn flush(&mut self)->std::io::Result<()>{Ok(())}
    }
    let bytes=Rc::new(RefCell::new(Vec::new()));
    let db=Connection::open_in_memory()?;
    crate::mail::init(&db)?;
    db.execute_batch("INSERT INTO messages(id,owner,remote_folder,remote_uidvalidity,remote_uid,folder) VALUES
        (1,'a','INBOX',42,1,'inbox'),(2,'a','INBOX',42,2,'inbox');
        INSERT INTO mail_mime(mid,html) VALUES(1,'old');")?;
    let raw="From: x@example.org\r\nSubject: New\r\n\r\nHello";
    let mut replies=String::from("a1 OK login\r\n* 3 EXISTS\r\n* OK [UIDVALIDITY 42] valid\r\na2 OK selected\r\n* 1 FETCH (UID 1 FLAGS (\\Seen \\Flagged) RFC822.SIZE 80)\r\n* 2 FETCH (UID 3 FLAGS () RFC822.SIZE 80)\r\n* 3 FETCH (UID 4 FLAGS () RFC822.SIZE 80)\r\na3 OK metadata\r\n");
    for uid in [3,4] {
        replies+=&format!("* {} FETCH (UID {uid} FLAGS () BODY[] {{{}}}\r\n{raw})\r\n",uid-1,raw.len());
    }
    replies+="a4 OK bodies\r\n";
    let wire=Wire(Cursor::new(replies.into_bytes()),bytes.clone());
    let mut session=::imap::Client::new(wire).login("test","test").map_err(|(e,_)|e)?;
    let folder=RemoteFolder{remote:"INBOX".into(),local:"inbox".into(),attributes:String::new(),delimiter:"/".into(),selectable:true};
    sync_folder(&mut session,&db,"a",&folder,&mut json!({"notifications":[]}))?;
    assert_eq!(db.query_row("SELECT count(*) FROM messages",[],|r|r.get::<_,usize>(0))?,3);
    assert!(db.query_row("SELECT starred=1 AND unread=0 FROM messages WHERE id=1",[],|r|r.get::<_,bool>(0))?);
    assert_eq!(db.query_row("SELECT count(*) FROM messages WHERE remote_uid=2",[],|r|r.get::<_,usize>(0))?,0);
    let sent=String::from_utf8(bytes.borrow().clone())?;
    assert!(sent.contains("UID FETCH 4,3 "),"{sent}");
    assert_eq!(sent.lines().count(),4);
    Ok(())
}
