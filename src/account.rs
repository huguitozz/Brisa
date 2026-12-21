//! Configuración no secreta de cuentas, llavero del sistema y OAuth 2.0.
//!
//! Las contraseñas y los tokens nunca se guardan en SQLite. Si el usuario
//! activa «recordar», el secreto completo vive en Windows Credential Manager
//! o en Secret Service (GNOME Keyring/KWallet). La base solo conserva
//! servidores, proveedor y parámetros públicos de OAuth, como el Client ID.

use crate::setup::Account;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};

const SERVICE: &str = "Brisa correo";

fn entry(email: &str) -> Result<keyring::Entry> {
    Ok(keyring::Entry::new(SERVICE, email)?)
}

pub fn save_secret(account: &Account) -> Result<()> {
    let secret = json!({
        "password": account.password,
        "access_token": account.access_token,
        "refresh_token": account.refresh_token,
        "token_expiry": account.token_expiry,
    })
    .to_string();
    entry(&account.email)?.set_password(&secret)?;
    Ok(())
}

pub fn load_secret(account: &mut Account) -> Result<bool> {
    let raw = match entry(&account.email)?.get_password() {
        Ok(raw) => raw,
        Err(keyring::Error::NoEntry) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let value: Value = serde_json::from_str(&raw).context("La credencial guardada está dañada")?;
    account.password = value["password"].as_str().unwrap_or_default().to_owned();
    account.access_token = value["access_token"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    account.refresh_token = value["refresh_token"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    account.token_expiry = value["token_expiry"].as_i64().unwrap_or_default();
    Ok(true)
}

pub fn delete_secret(email: &str) -> Result<()> {
    match entry(email)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub fn save_config(db: &Connection, account: &Account) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO profiles(email) VALUES(?)",
        [&account.email],
    )?;
    db.execute(
        r#"UPDATE profiles SET provider=?,imap_host=?,smtp_host=?,smtp_port=?,
           imap_user=?,auth_kind=?,oauth_client_id=?,oauth_auth_url=?,
           oauth_token_url=?,oauth_scopes=?,oauth_redirect=?,remember_secret=?
           WHERE email=?"#,
        params![
            account.provider,
            account.imap,
            account.smtp,
            account.port,
            account.imap_user,
            if account.auth_kind.is_empty() {
                "password"
            } else {
                &account.auth_kind
            },
            account.oauth_client_id,
            account.oauth_auth_url,
            account.oauth_token_url,
            account.oauth_scopes,
            account.oauth_redirect,
            account.remember,
            account.email,
        ],
    )?;
    Ok(())
}

pub fn load_config(db: &Connection, email: &str) -> Result<Option<Account>> {
    let row = db
        .query_row(
            r#"SELECT provider,imap_host,smtp_host,smtp_port,imap_user,auth_kind,
               oauth_client_id,oauth_auth_url,oauth_token_url,oauth_scopes,
               oauth_redirect,remember_secret FROM profiles WHERE email=?"#,
            [email],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<u16>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                    r.get::<_, Option<String>>(10)?,
                    r.get::<_, Option<bool>>(11)?,
                ))
            },
        )
        .optional()?;
    let Some(row) = row else { return Ok(None) };
    let mut account = Account {
        email: email.to_owned(),
        provider: row.0.unwrap_or_default(),
        imap: row.1.unwrap_or_default(),
        smtp: row.2.unwrap_or_default(),
        port: row.3.unwrap_or(465),
        imap_user: row.4.unwrap_or_else(|| email.to_owned()),
        auth_kind: row.5.unwrap_or_else(|| "password".into()),
        oauth_client_id: row.6.unwrap_or_default(),
        oauth_auth_url: row.7.unwrap_or_default(),
        oauth_token_url: row.8.unwrap_or_default(),
        oauth_scopes: row.9.unwrap_or_default(),
        oauth_redirect: row.10.unwrap_or_default(),
        remember: row.11.unwrap_or(false),
        ..Default::default()
    };
    if account.imap.is_empty() || account.smtp.is_empty() {
        return Ok(None);
    }
    if account.remember {
        let _ = load_secret(&mut account);
    }
    Ok(Some(account))
}

/// Restaura al arrancar las sesiones que el usuario pidió recordar. No se
/// verifica la red aquí: la primera sincronización informa de cualquier error.
pub fn restore_sessions(db: &Connection) -> usize {
    let Ok(mut stmt) = db.prepare("SELECT email FROM profiles WHERE remember_secret=1") else {
        return 0;
    };
    let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
        return 0;
    };
    let emails: Vec<_> = rows.flatten().collect();
    let mut restored = 0;
    for email in emails {
        if let Ok(Some(account)) = load_config(db, &email) {
            let usable = if account.oauth() {
                !account.refresh_token.is_empty() || !account.access_token.is_empty()
            } else {
                !account.password.is_empty()
            };
            if usable {
                crate::setup::remember_session(account);
                restored += 1;
            }
        }
    }
    restored
}

pub fn forget(db: &Connection, email: &str) -> Result<()> {
    delete_secret(email)?;
    crate::setup::forget_session(email);
    db.execute(
        "UPDATE profiles SET remember_secret=0 WHERE email=?",
        [email],
    )?;
    Ok(())
}

fn random_token(bytes: usize) -> Result<String> {
    let mut data = vec![0u8; bytes];
    getrandom::fill(&mut data).map_err(|e| anyhow::anyhow!("No se pudo generar aleatoriedad: {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(data))
}

fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn validate_oauth(account: &Account) -> Result<()> {
    ensure!(
        !account.oauth_client_id.trim().is_empty(),
        "Introduce el Client ID de OAuth de tu aplicación"
    );
    for (label, raw) in [
        ("autorización", &account.oauth_auth_url),
        ("token", &account.oauth_token_url),
    ] {
        let url = url::Url::parse(raw)
            .with_context(|| format!("La URL OAuth de {label} no es válida"))?;
        ensure!(
            url.scheme() == "https",
            "La URL OAuth de {label} debe usar HTTPS"
        );
    }
    ensure!(
        !account.oauth_scopes.trim().is_empty(),
        "Introduce los permisos OAuth solicitados"
    );
    Ok(())
}

fn redirect_target(account: &Account) -> Result<(TcpListener, String)> {
    if account.oauth_redirect.trim().is_empty() {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        return Ok((
            listener,
            format!("http://127.0.0.1:{port}/oauth2/callback"),
        ));
    }
    let redirect = url::Url::parse(account.oauth_redirect.trim())
        .context("La URL de retorno OAuth no es válida")?;
    ensure!(
        redirect.scheme() == "http"
            && matches!(redirect.host_str(), Some("127.0.0.1" | "localhost"))
            && redirect.username().is_empty()
            && redirect.password().is_none(),
        "El retorno OAuth debe ser http://127.0.0.1 o http://localhost"
    );
    let port = redirect.port().unwrap_or(80);
    let listener = TcpListener::bind(("127.0.0.1", port)).with_context(|| {
        format!("No se pudo escuchar en el puerto local {port} para OAuth")
    })?;
    Ok((listener, redirect.to_string()))
}

fn read_callback(listener: &TcpListener, expected_state: &str) -> Result<String> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(240);
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                if let Some(code) = callback_code(&mut stream, expected_state)? {
                    return Ok(code);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                ensure!(
                    Instant::now() < deadline,
                    "Se agotó el tiempo esperando la autorización OAuth"
                );
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn callback_code(stream: &mut TcpStream, expected_state: &str) -> Result<Option<String>> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut buffer = [0u8; 8192];
    let read = stream.read(&mut buffer)?;
    let request = String::from_utf8_lossy(&buffer[..read]);
    let Some(path) = request
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
    else {
        return Ok(None);
    };
    let url = url::Url::parse(&format!("http://127.0.0.1{path}"))?;
    let pairs: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    if !pairs.contains_key("code") && !pairs.contains_key("error") {
        let _ = stream.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nEsperando OAuth",
        );
        return Ok(None);
    }
    let ok = pairs.get("state").is_some_and(|s| s == expected_state)
        && pairs.contains_key("code");
    let body = if ok {
        "<h1>Brisa ya está autorizado</h1><p>Puedes cerrar esta pestaña y volver a Brisa.</p>"
    } else {
        "<h1>No se completó la autorización</h1><p>Vuelve a Brisa e inténtalo de nuevo.</p>"
    };
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(response.as_bytes());
    ensure!(
        pairs.get("state").is_some_and(|s| s == expected_state),
        "La respuesta OAuth no coincide con la solicitud"
    );
    if let Some(error) = pairs.get("error") {
        bail!("El proveedor rechazó OAuth: {error}");
    }
    Ok(pairs.get("code").cloned())
}

fn token_request(account: &Account, form: &[(&str, &str)]) -> Result<Value> {
    let response = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(25))
        .build()?
        .post(&account.oauth_token_url)
        .form(form)
        .send()
        .context("No se pudo contactar con el servidor OAuth")?;
    let status = response.status();
    let value: Value = response
        .json()
        .context("El servidor OAuth devolvió una respuesta no válida")?;
    ensure!(
        status.is_success() && value["access_token"].is_string(),
        "OAuth falló: {}",
        value["error_description"]
            .as_str()
            .or_else(|| value["error"].as_str())
            .unwrap_or("respuesta sin token")
    );
    Ok(value)
}

fn apply_tokens(account: &mut Account, value: &Value) {
    account.access_token = value["access_token"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    if let Some(refresh) = value["refresh_token"].as_str().filter(|s| !s.is_empty()) {
        account.refresh_token = refresh.to_owned();
    }
    let seconds = value["expires_in"].as_i64().unwrap_or(3600).max(60);
    account.token_expiry = chrono::Utc::now().timestamp() + seconds;
}

/// Flujo Authorization Code + PKCE para una aplicación de escritorio.
/// Brisa no incluye Client IDs ajenos: el usuario registra su aplicación y
/// pega aquí su identificador público; no se necesita ningún secreto.
pub fn authorize(account: &mut Account) -> Result<()> {
    validate_oauth(account)?;
    let verifier = random_token(48)?;
    let state = random_token(32)?;
    let (listener, redirect) = redirect_target(account)?;
    let mut auth = url::Url::parse(&account.oauth_auth_url)?;
    auth.query_pairs_mut()
        .append_pair("client_id", account.oauth_client_id.trim())
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", &redirect)
        .append_pair("scope", account.oauth_scopes.trim())
        .append_pair("state", &state)
        .append_pair("code_challenge", &pkce_challenge(&verifier))
        .append_pair("code_challenge_method", "S256")
        .append_pair("login_hint", &account.email)
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent");
    webbrowser::open(auth.as_str()).context("No se pudo abrir el navegador para OAuth")?;
    let code = read_callback(&listener, &state)?;
    let value = token_request(
        account,
        &[
            ("client_id", account.oauth_client_id.trim()),
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("code_verifier", &verifier),
        ],
    )?;
    apply_tokens(account, &value);
    ensure!(
        !account.refresh_token.is_empty(),
        "El proveedor no entregó un token de renovación; revisa los permisos offline_access"
    );
    Ok(())
}

pub fn refresh(account: &mut Account) -> Result<()> {
    validate_oauth(account)?;
    ensure!(
        !account.refresh_token.is_empty(),
        "Falta el token de renovación OAuth; vuelve a conectar la cuenta"
    );
    let value = token_request(
        account,
        &[
            ("client_id", account.oauth_client_id.trim()),
            ("grant_type", "refresh_token"),
            ("refresh_token", &account.refresh_token),
            ("scope", account.oauth_scopes.trim()),
        ],
    )?;
    apply_tokens(account, &value);
    Ok(())
}

/// Renueva el access token si caduca en menos de un minuto y persiste el
/// resultado en la sesión y, si procede, en el llavero.
pub fn ensure_fresh(account: &mut Account) -> Result<()> {
    if !account.oauth()
        || (!account.access_token.is_empty()
            && account.token_expiry > chrono::Utc::now().timestamp() + 60)
    {
        return Ok(());
    }
    refresh(account)?;
    crate::setup::remember_session(account.clone());
    if account.remember {
        let _ = save_secret(account);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_es_estable() {
        // Vector de ejemplo de RFC 7636.
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn oauth_exige_https_y_client_id() {
        let mut account = Account {
            auth_kind: "oauth".into(),
            oauth_auth_url: "http://example.org/auth".into(),
            oauth_token_url: "https://example.org/token".into(),
            oauth_scopes: "mail".into(),
            ..Default::default()
        };
        assert!(validate_oauth(&account).is_err());
        account.oauth_client_id = "cliente".into();
        account.oauth_auth_url = "https://example.org/auth".into();
        assert!(validate_oauth(&account).is_ok());
    }
}

pub fn remove_local(db:&Connection,email:&str)->Result<bool>{
    let tx=db.unchecked_transaction()?;
    let remember:bool=tx.query_row("SELECT remember_secret FROM profiles WHERE email=?",[email],|r|r.get(0))?;
    for table in ["attachments","message_labels","mail_mime"] {
        tx.execute(&format!("DELETE FROM {table} WHERE mid IN (SELECT id FROM messages WHERE owner=?)"),[email])?;
    }
    for table in ["messages","mail_outbox","mail_settings","contacts","mail_folders","mail_rules","mail_templates","trusted_senders","saved_searches"] {
        tx.execute(&format!("DELETE FROM {table} WHERE owner=?"),[email])?;
    }
    tx.execute("DELETE FROM profiles WHERE email=?",[email])?;
    tx.execute("DELETE FROM active_profile WHERE me=? OR NOT EXISTS(SELECT 1 FROM profiles)",[email])?;
    tx.execute("INSERT OR IGNORE INTO active_profile(id,me) SELECT 1,email FROM profiles ORDER BY email LIMIT 1",[])?;
    let has=tx.query_row("SELECT EXISTS(SELECT 1 FROM profiles)",[],|r|r.get(0))?;
    if remember {delete_secret(email)?;}
    tx.commit()?;
    crate::setup::forget_session(email);
    Ok(has)
}
