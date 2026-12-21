//! Aplicación pública de escritorio, autorización en navegador con PKCE.
use anyhow::{Context, Result, ensure};
use oauth2::{
    AuthUrl, AuthorizationCode, ClientId, CsrfToken, PkceCodeChallenge, RedirectUrl, RefreshToken,
    Scope, TokenResponse, TokenUrl, basic::BasicClient, reqwest,
};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub struct Tokens {
    id: String,
    access: String,
    refresh: Option<RefreshToken>,
    until: Instant,
}
pub type Session = Arc<Mutex<Tokens>>;
fn transport() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::ClientBuilder::new()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(25))
        .build()?)
}
fn client(
    id: &str,
) -> Result<
    BasicClient<
        oauth2::EndpointSet,
        oauth2::EndpointNotSet,
        oauth2::EndpointNotSet,
        oauth2::EndpointNotSet,
        oauth2::EndpointSet,
    >,
> {
    Ok(BasicClient::new(ClientId::new(id.to_owned()))
        .set_auth_uri(AuthUrl::new(
            "https://login.microsoftonline.com/common/oauth2/v2.0/authorize".into(),
        )?)
        .set_token_uri(TokenUrl::new(
            "https://login.microsoftonline.com/common/oauth2/v2.0/token".into(),
        )?))
}
fn deadline(valid: Option<Duration>) -> Instant {
    Instant::now()
        + valid
            .unwrap_or(Duration::from_secs(3600))
            .saturating_sub(Duration::from_secs(90))
}
pub fn valid_id(s: &str) -> bool {
    regex::Regex::new("(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")
        .unwrap()
        .is_match(s)
}
fn response_code(line: &str, expected: &str) -> Option<String> {
    let path = line.strip_prefix("GET ")?.split_whitespace().next()?;
    if !path.starts_with("/?") {
        return None;
    }
    let url = url::Url::parse(&format!("http://localhost{path}")).ok()?;
    let get = |key: &str| {
        url.query_pairs()
            .find(|(k, _)| k == key)
            .map(|p| p.1.into_owned())
    };
    if get("state")? != expected {
        return None;
    }
    Some(get("code").unwrap_or_default())
}
pub fn authorize(id: String, email: &str, cancel: &AtomicBool) -> Result<Session> {
    ensure!(valid_id(&id), "Identificador de aplicación no válido.");
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let client =
        client(&id)?.set_redirect_uri(RedirectUrl::new(format!("http://localhost:{port}/"))?);
    let (pkce, verifier) = PkceCodeChallenge::new_random_sha256();
    let (url, state) = client
        .authorize_url(CsrfToken::new_random)
        .add_scope(Scope::new(
            "https://outlook.office.com/IMAP.AccessAsUser.All".into(),
        ))
        .add_scope(Scope::new("https://outlook.office.com/SMTP.Send".into()))
        .add_scope(Scope::new("offline_access".into()))
        .add_extra_param("login_hint", email)
        .set_pkce_challenge(pkce)
        .url();
    webbrowser::open(url.as_str()).context("No se pudo abrir el navegador.")?;
    let start = Instant::now();
    let code = loop {
        ensure!(
            !cancel.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(240),
            "Autorización cancelada o caducada."
        );
        let (mut sock, _) = match listener.accept() {
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(80));
                continue;
            }
            other => other?,
        };
        sock.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut bytes = [0u8; 16384];
        let mut len = 0;
        while len < bytes.len() {
            let Ok(n) = sock.read(&mut bytes[len..]) else {
                break;
            };
            if n == 0 {
                break;
            }
            len += n;
            if bytes[..len].windows(4).any(|s| s == b"\r\n\r\n") {
                break;
            }
        }
        let line = std::str::from_utf8(&bytes[..len])
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or("");
        let Some(code) = response_code(line, state.secret()) else {
            let _ = sock.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n");
            continue;
        };
        let _=sock.write_all(b"HTTP/1.1 200 OK\r\nCache-Control: no-store\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\nVuelve a Brisa para comprobar el resultado. Puedes cerrar esta ventana.");
        ensure!(!code.is_empty(), "Microsoft no ha autorizado el acceso.");
        break code;
    };
    let response = client
        .exchange_code(AuthorizationCode::new(code))
        .set_pkce_verifier(verifier)
        .request(&transport()?)
        .map_err(|_| anyhow::anyhow!("No se pudo obtener la autorización de Microsoft."))?;
    Ok(Arc::new(Mutex::new(Tokens {
        id,
        access: response.access_token().secret().clone(),
        refresh: response.refresh_token().cloned(),
        until: deadline(response.expires_in()),
    })))
}
pub fn access(session: &Session) -> Result<String> {
    let mut t = session
        .lock()
        .map_err(|_| anyhow::anyhow!("Sesión no disponible"))?;
    if Instant::now() >= t.until {
        let response = client(&t.id)?
            .exchange_refresh_token(t.refresh.as_ref().context("Vuelve a conectar Microsoft.")?)
            .request(&transport()?)
            .map_err(|_| anyhow::anyhow!("Vuelve a conectar Microsoft."))?;
        t.until = deadline(response.expires_in());
        t.access = response.access_token().secret().clone();
        if let Some(new) = response.refresh_token() {
            t.refresh = Some(new.clone())
        }
    }
    Ok(t.access.clone())
}
#[test]
fn valida_retorno() {
    assert_eq!(
        response_code("GET /?code=ok&state=a HTTP/1.1", "a").as_deref(),
        Some("ok")
    );
    assert!(response_code("GET /?code=otro&state=b HTTP/1.1", "a").is_none());
    assert!(!valid_id("invalido"));
}
