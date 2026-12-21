//! Bloque general: copia cifrada, restauración, recuperación ante cierres,
//! registro local, mantenimiento, actualizaciones e idiomas de interfaz.

use anyhow::{Context, Result, bail, ensure};
use argon2::Argon2;
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit},
};
use rusqlite::Connection;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const MAGIC: &[u8] = b"BRISA-BACKUP-1\n";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

// ------------------------------------------------------------- ajustes

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS app_settings(key TEXT PRIMARY KEY,value TEXT);",
    )?;
    Ok(())
}
pub fn get(db: &Connection, key: &str) -> Option<String> {
    db.query_row("SELECT value FROM app_settings WHERE key=?", [key], |r| {
        r.get(0)
    })
    .ok()
}
pub fn set(db: &Connection, key: &str, value: &str) -> Result<()> {
    db.execute(
        "INSERT INTO app_settings(key,value) VALUES(?,?) \
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        rusqlite::params![key, value],
    )?;
    Ok(())
}

// ------------------------------------------------------------- registro

pub fn log_path(dir: &Path) -> PathBuf {
    dir.join("brisa.log")
}
pub fn log_event(dir: &Path, message: &str) {
    let path = log_path(dir);
    if fs::metadata(&path).is_ok_and(|meta| meta.len() > 1024 * 1024) {
        let _ = fs::rename(&path, dir.join("brisa.log.1"));
    }
    // Nunca registrar credenciales ni contenido: solo eventos cortos.
    let clean: String = message
        .chars()
        .filter(|c| !c.is_control() || *c == ' ')
        .take(300)
        .collect();
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(
            file,
            "{} {}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            clean
        );
    }
}
pub fn read_log(dir: &Path) -> String {
    let Ok(mut file) = fs::File::open(log_path(dir)) else {
        return "Todavía no hay registro.".into();
    };
    let mut text = String::new();
    let _ = file.read_to_string(&mut text);
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(200)..].join("\n")
}

// ------------------------------------------- recuperación ante cierres

fn session_path(dir: &Path) -> PathBuf {
    dir.join("sesion.json")
}
/// Devuelve true si la sesión anterior no se cerró limpiamente.
pub fn mark_session_start(dir: &Path) -> bool {
    let recovered = fs::read_to_string(session_path(dir))
        .map(|text| text.contains("\"clean\":false"))
        .unwrap_or(false);
    let _ = fs::write(
        session_path(dir),
        format!(
            "{{\"clean\":false,\"started\":\"{}\"}}",
            chrono::Local::now().to_rfc3339()
        ),
    );
    if recovered {
        log_event(dir, "Sesión anterior cerrada de forma inesperada; datos recuperados");
    }
    recovered
}
pub fn mark_session_clean(dir: &Path) {
    let _ = fs::write(session_path(dir), "{\"clean\":true}");
    log_event(dir, "Cierre limpio");
}

// ------------------------------------------------- copia cifrada

fn derive_key(password: &str, salt: &[u8]) -> Result<[u8; 32]> {
    ensure!(password.chars().count() >= 8, "La contraseña debe tener al menos 8 caracteres");
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| anyhow::anyhow!("No se pudo derivar la clave: {e}"))?;
    Ok(key)
}
fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("Aleatoriedad no disponible: {e}"))?;
    Ok(bytes)
}
pub fn encrypt_backup(plain: &[u8], password: &str) -> Result<Vec<u8>> {
    let salt = random_bytes::<16>()?;
    let nonce = random_bytes::<24>()?;
    let key = derive_key(password, &salt)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    let ciphertext = cipher
        .encrypt(XNonce::from_slice(&nonce), plain)
        .map_err(|_| anyhow::anyhow!("No se pudo cifrar la copia"))?;
    let mut out = Vec::with_capacity(MAGIC.len() + 16 + 24 + ciphertext.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}
pub fn decrypt_backup(data: &[u8], password: &str) -> Result<Vec<u8>> {
    ensure!(data.starts_with(MAGIC), "No es una copia cifrada de Brisa");
    let rest = &data[MAGIC.len()..];
    ensure!(rest.len() > 16 + 24 + 16, "Copia cifrada incompleta");
    let (salt, rest) = rest.split_at(16);
    let (nonce, ciphertext) = rest.split_at(24);
    let key = derive_key(password, salt)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    cipher
        .decrypt(XNonce::from_slice(nonce), ciphertext)
        .map_err(|_| anyhow::anyhow!("Contraseña incorrecta o copia dañada"))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("Carpeta no válida")?)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

/// Exporta la base cifrada con Argon2id + XChaCha20-Poly1305.
pub fn export_encrypted(db: &Connection, dest: &Path, password: &str) -> Result<()> {
    let dir = dest.parent().context("Selecciona una carpeta válida")?;
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    db.backup(rusqlite::DatabaseName::Main, tmp.path(), None)?;
    let plain = fs::read(tmp.path())?;
    let encrypted = encrypt_backup(&plain, password)?;
    write_atomic(dest, &encrypted)
}

fn validate_database(path: &Path) -> Result<()> {
    let mut header = [0u8; 16];
    fs::File::open(path)?.read_exact(&mut header)?;
    ensure!(&header == b"SQLite format 3\0", "La copia no contiene una base válida");
    let db = Connection::open(path)?;
    let integrity: String = db.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    ensure!(integrity == "ok", "La copia no supera la comprobación de integridad: {integrity}");
    let tables: i64 = db.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('docs','messages','profiles')",
        [],
        |r| r.get(0),
    )?;
    ensure!(tables >= 2, "La copia no parece una base de Brisa");
    Ok(())
}

/// Descifra y deja la restauración preparada para el próximo arranque,
/// cuando la base actual ya no esté abierta. Devuelve la ruta preparada.
pub fn stage_restore(dir: &Path, source: &Path, password: &str) -> Result<PathBuf> {
    let data = fs::read(source)?;
    ensure!(data.len() <= 512 * 1024 * 1024, "La copia supera los 512 MB");
    let plain = decrypt_backup(&data, password)?;
    let staged = dir.join("restaurar-al-arrancar.sqlite");
    write_atomic(&staged, &plain)?;
    if let Err(error) = validate_database(&staged) {
        let _ = fs::remove_file(&staged);
        return Err(error);
    }
    log_event(dir, "Restauración cifrada preparada para el próximo arranque");
    Ok(staged)
}

/// Al arrancar, antes de abrir la base: si hay restauración preparada,
/// guarda la base actual como copia previa y pone la restaurada en su sitio.
pub fn apply_staged_restore(dir: &Path, db_path: &Path) -> Result<bool> {
    let staged = dir.join("restaurar-al-arrancar.sqlite");
    if !staged.exists() {
        return Ok(false);
    }
    validate_database(&staged)?;
    if db_path.exists() {
        let previous = dir.join(format!(
            "brisa-antes-de-restaurar-{}.sqlite",
            chrono::Local::now().format("%Y-%m-%d-%H%M%S")
        ));
        fs::copy(db_path, &previous)?;
        // WAL/SHM de la base anterior no deben mezclarse con la nueva.
        let _ = fs::remove_file(db_path.with_extension("sqlite-wal"));
        let _ = fs::remove_file(db_path.with_extension("sqlite-shm"));
    }
    fs::rename(&staged, db_path)?;
    log_event(dir, "Base restaurada desde copia cifrada");
    Ok(true)
}

// ------------------------------------------------------- mantenimiento

pub fn maintenance(db: &Connection) -> Result<String> {
    let integrity: String = db.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    ensure!(integrity == "ok", "Integridad: {integrity}");
    let docs: i64 = db
        .query_row("SELECT count(*) FROM docs", [], |r| r.get(0))
        .unwrap_or_default();
    let messages: i64 = db
        .query_row("SELECT count(*) FROM messages", [], |r| r.get(0))
        .unwrap_or_default();
    // Historial acotado y cola de salida con error muy antigua fuera.
    let history_pruned = db.execute(
        "DELETE FROM history WHERE rev <= (SELECT rev-50 FROM docs WHERE docs.id=history.id)",
        [],
    )
    .unwrap_or_default();
    let _ = db.execute_batch(
        "INSERT INTO docs_fts(docs_fts) VALUES('rebuild');          INSERT INTO mail_fts(mail_fts) VALUES('rebuild');",
    );
    db.execute_batch("ANALYZE; VACUUM;")?;
    Ok(format!(
        "Integridad correcta · {docs} documentos · {messages} mensajes · historial podado: {history_pruned} · índice y base optimizados"
    ))
}

// ----------------------------------------------------- actualizaciones

#[derive(Clone, Debug)]
pub struct UpdateInfo {
    pub version: String,
    pub notes: String,
    pub url: String,
    pub asset_url: Option<String>,
    pub asset_name: Option<String>,
}

fn version_parts(version: &str) -> Vec<u64> {
    version
        .trim()
        .trim_start_matches('v')
        .split(['.', '-', '+'])
        .filter_map(|part| part.parse::<u64>().ok())
        .collect()
}
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let mut a = version_parts(candidate);
    let mut b = version_parts(current);
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    a > b
}

/// Consulta la última release pública de GitHub. Solo lectura: descargar
/// o instalar siempre requiere confirmación de la persona.
pub fn check_update() -> Result<Option<UpdateInfo>> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent(format!("Brisa/{VERSION}"))
        .build()?;
    let response=client.get("https://api.github.com/repos/huguitozz/Brisa/releases/latest").send();
    let value:serde_json::Value=match response {
        Ok(r) if r.status().is_success()=>r.json()?,
        _=>{
            let manifest=client.get("https://raw.githubusercontent.com/huguitozz/Brisa/main/downloads/latest.json").send()?.error_for_status()?;
            manifest.json()?
        }
    };
    let tag = value["tag_name"].as_str().unwrap_or_default().to_owned();
    if tag.is_empty() || !is_newer(&tag, VERSION) {
        return Ok(None);
    }
    let asset = value["assets"].as_array().and_then(|assets| {
        assets.iter().find(|asset| {
            let name = asset["name"].as_str().unwrap_or_default().to_lowercase();
            (cfg!(windows) && (name.ends_with(".exe") || name.ends_with(".msi")))
                || (!cfg!(windows)
                    && (name.ends_with(".appimage")
                        || name.ends_with(".deb")
                        || name.ends_with(".tar.gz")))
        })
    });
    Ok(Some(UpdateInfo {
        version: tag.trim_start_matches('v').to_owned(),
        notes: value["body"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(2000)
            .collect(),
        url: value["html_url"].as_str().unwrap_or_default().to_owned(),
        asset_url: asset
            .and_then(|asset| asset["browser_download_url"].as_str())
            .map(str::to_owned),
        asset_name: asset
            .and_then(|asset| asset["name"].as_str())
            .map(str::to_owned),
    }))
}

// ------------------------------------------------------------- idiomas

pub fn language(db: &Connection) -> String {
    get(db, "language")
        .filter(|lang| matches!(lang.as_str(), "es" | "ca" | "en"))
        .unwrap_or_else(|| "es".into())
}

/// Traducciones de la interfaz principal y de configuración. El resto de
/// pantallas conserva el español de momento.
pub fn tr(lang: &str, key: &str) -> &'static str {
    match (lang, key) {
        ("ca", "mail") => "Correu",
        ("en", "mail") => "Mail",
        (_, "mail") => "Correo",
        ("ca", "docs") => "Documents",
        ("en", "docs") => "Documents",
        (_, "docs") => "Documentos",
        ("ca", "settings") => "Configuració",
        ("en", "settings") => "Settings",
        (_, "settings") => "Configuración",
        ("ca", "search_mail") => "Cerca al correu",
        ("en", "search_mail") => "Search mail",
        (_, "search_mail") => "Buscar en el correo",
        ("ca", "search_docs") => "Cerca documents",
        ("en", "search_docs") => "Search documents",
        (_, "search_docs") => "Buscar documentos",
        ("ca", "appearance") => "APARENÇA",
        ("en", "appearance") => "APPEARANCE",
        (_, "appearance") => "APARIENCIA",
        ("ca", "account") => "COMPTE I CORREU",
        ("en", "account") => "ACCOUNT AND MAIL",
        (_, "account") => "CUENTA Y CORREO",
        ("ca", "data") => "DADES I CÒPIES",
        ("en", "data") => "DATA AND BACKUPS",
        (_, "data") => "DATOS Y COPIAS",
        ("ca", "editor") => "EDITOR I DOCUMENTS",
        ("en", "editor") => "EDITOR AND DOCUMENTS",
        (_, "editor") => "EDITOR Y DOCUMENTOS",
        ("ca", "general") => "GENERAL I ACCESSIBILITAT",
        ("en", "general") => "GENERAL AND ACCESSIBILITY",
        (_, "general") => "GENERAL Y ACCESIBILIDAD",
        ("ca", "close") => "Tanca",
        ("en", "close") => "Close",
        (_, "close") => "Cerrar",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copia_cifrada_ida_y_vuelta() -> Result<()> {
        let plain = b"SQLite format 3\0contenido de prueba";
        let encrypted = encrypt_backup(plain, "contrasena-larga")?;
        assert!(!encrypted.windows(plain.len()).any(|w| w == plain));
        assert_eq!(decrypt_backup(&encrypted, "contrasena-larga")?, plain);
        assert!(decrypt_backup(&encrypted, "otra-contrasena").is_err());
        assert!(encrypt_backup(plain, "corta").is_err());
        Ok(())
    }

    #[test]
    fn restauracion_preparada_y_aplicada() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let source_db = tmp.path().join("origen.sqlite");
        {
            let db = Connection::open(&source_db)?;
            db.execute_batch(
                "CREATE TABLE docs(id INTEGER); CREATE TABLE messages(id INTEGER); INSERT INTO docs VALUES(7);",
            )?;
        }
        let plain = fs::read(&source_db)?;
        let encrypted_path = tmp.path().join("copia.brisa-backup");
        fs::write(&encrypted_path, encrypt_backup(&plain, "contrasena-larga")?)?;
        let current = tmp.path().join("brisa.sqlite");
        {
            let db = Connection::open(&current)?;
            db.execute_batch("CREATE TABLE docs(id INTEGER); CREATE TABLE messages(id INTEGER);")?;
        }
        stage_restore(tmp.path(), &encrypted_path, "contrasena-larga")?;
        assert!(apply_staged_restore(tmp.path(), &current)?);
        let db = Connection::open(&current)?;
        let value: i64 = db.query_row("SELECT id FROM docs", [], |r| r.get(0))?;
        assert_eq!(value, 7);
        // La base anterior quedó guardada.
        assert!(
            fs::read_dir(tmp.path())?.any(|entry| entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("brisa-antes-de-restaurar"))
        );
        Ok(())
    }

    #[test]
    fn versiones_e_idiomas() {
        assert!(is_newer("v1.6.0", "1.5.1"));
        assert!(!is_newer("1.5.1", "1.5.1"));
        assert!(!is_newer("1.4.9", "1.5.1"));
        assert_eq!(tr("ca", "mail"), "Correu");
        assert_eq!(tr("en", "settings"), "Settings");
        assert_eq!(tr("es", "docs"), "Documentos");
    }

    #[test]
    fn sesion_y_registro() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!mark_session_start(tmp.path()));
        assert!(mark_session_start(tmp.path()));
        mark_session_clean(tmp.path());
        assert!(!mark_session_start(tmp.path()));
        log_event(tmp.path(), "Evento de prueba");
        assert!(read_log(tmp.path()).contains("Evento de prueba"));
    }
}
