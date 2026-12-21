#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Gmail,
    Microsoft,
    Yahoo,
    Apple,
    Gmx,
    Mail,
    Aol,
    Manual,
}
use Provider::*;
pub const OPTIONS: [Provider; 8] = [Gmail, Microsoft, Yahoo, Apple, Gmx, Mail, Aol, Manual];
impl Provider {
    pub fn detect(input: &str) -> Self {
        let Some((_, domain)) = input.trim().rsplit_once('@') else {
            return Manual;
        };
        let domain = domain.to_ascii_lowercase();
        if domain.ends_with(".onmicrosoft.com") {
            return Microsoft;
        }
        match domain.as_str() {
            "gmail.com" | "googlemail.com" => Gmail,
            "outlook.com" | "outlook.es" | "hotmail.com" | "hotmail.es" | "live.com"
            | "live.es" | "msn.com" => Microsoft,
            "yahoo.com" | "yahoo.es" | "yahoo.co.uk" | "yahoo.de" | "yahoo.fr" | "yahoo.it"
            | "yahoo.com.mx" | "yahoo.com.ar" | "yahoo.com.br" | "yahoo.ca" | "ymail.com"
            | "rocketmail.com" => Yahoo,
            "icloud.com" | "me.com" | "mac.com" => Apple,
            "gmx.com" | "gmx.us" | "gmx.es" | "gmx.co.uk" => Gmx,
            "aol.com" => Aol,
            "mail.com" => Mail,
            _ => Manual,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Gmail => "Gmail",
            Microsoft => "Outlook / Microsoft 365",
            Yahoo => "Yahoo Mail",
            Apple => "iCloud Mail",
            Gmx => "GMX",
            Aol => "AOL Mail",
            Mail => "mail.com",
            Manual => "Configuración manual",
        }
    }
    pub fn servers(self) -> (&'static str, &'static str, u16) {
        match self {
            Gmail => ("imap.gmail.com", "smtp.gmail.com", 465),
            Microsoft => ("outlook.office365.com", "smtp.office365.com", 587),
            Yahoo => ("imap.mail.yahoo.com", "smtp.mail.yahoo.com", 465),
            Apple => ("imap.mail.me.com", "smtp.mail.me.com", 587),
            Gmx => ("imap.gmx.com", "mail.gmx.com", 587),
            Aol => ("imap.aol.com", "smtp.aol.com", 465),
            Mail => ("imap.mail.com", "smtp.mail.com", 587),
            Manual => ("", "", 465),
        }
    }
    /// URLs y permisos OAuth conocidos. El Client ID siempre lo aporta el
    /// usuario: Brisa no distribuye identificadores de aplicaciones ajenas.
    pub fn oauth(self) -> Option<(&'static str, &'static str, &'static str)> {
        match self {
            Gmail => Some((
                "https://accounts.google.com/o/oauth2/v2/auth",
                "https://oauth2.googleapis.com/token",
                "https://mail.google.com/",
            )),
            Microsoft => Some((
                "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
                "https://login.microsoftonline.com/common/oauth2/v2.0/token",
                "offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send",
            )),
            Yahoo | Aol => Some((
                "https://api.login.yahoo.com/oauth2/request_auth",
                "https://api.login.yahoo.com/oauth2/get_token",
                "mail-w",
            )),
            _ => None,
        }
    }
    pub fn help(self) -> (&'static str, &'static str) {
        match self {
            Gmail => (
                "Usa una contraseña de aplicación de Google o OAuth con el Client ID público de tu propia aplicación de escritorio.",
                "https://myaccount.google.com/apppasswords",
            ),
            Microsoft => (
                "Outlook y Microsoft 365 usan OAuth. Registra una aplicación de escritorio en Microsoft Entra, permite cuentas personales y de cualquier organización, añade http://localhost como retorno y pega aquí su Client ID público. No hace falta ningún secreto.",
                "https://entra.microsoft.com/",
            ),
            Yahoo => (
                "En Seguridad de la cuenta de Yahoo, genera una contraseña de aplicación para Brisa y pégala aquí.",
                "https://login.yahoo.com/account/security",
            ),
            Apple => (
                "En tu cuenta de Apple, entra en Inicio de sesión y seguridad y genera una contraseña específica para Brisa.",
                "https://account.apple.com/",
            ),
            Gmx => (
                "Activa el acceso POP3/IMAP en los ajustes de GMX. Con doble factor utiliza una contraseña de aplicación.",
                "https://support.gmx.com/pop-imap/imap/server.html",
            ),
            Mail => (
                "Se requiere mail.com Premium. Habilita IMAP y usa la contraseña para clientes de correo que indique tu cuenta.",
                "https://support.mail.com/premium/imap/server.html",
            ),
            Aol => (
                "En Seguridad de la cuenta de AOL, genera una contraseña de aplicación para Brisa.",
                "https://help.aol.com/articles/create-and-manage-app-password",
            ),
            Manual => (
                "Confirma los dos servidores con tu proveedor. Solo se admite IMAP con TLS en 993 y SMTP en 465 o 587. Si usas un dominio propio, también puedes seleccionar el proveedor arriba.",
                "",
            ),
        }
    }
}
#[test]
fn detecta_dominios() {
    for (s, p) in [
        ("Yo@GMAIL.COM ", Gmail),
        ("x@hotmail.es", Microsoft),
        ("a@live.com", Microsoft),
        ("a@empresa.onmicrosoft.com", Microsoft),
        ("x@yahoo.es", Yahoo),
        ("x@me.com", Apple),
        ("x@aol.com", Aol),
        ("x@gmx.com", Gmx),
        ("x@mail.com", Mail),
        ("x@gmail.com.example", Manual),
        ("x@miempresa.es", Manual),
    ] {
        assert_eq!(Provider::detect(s), p);
    }
    for p in OPTIONS {
        if p != Manual {
            let (i, s, port) = p.servers();
            assert!(!i.is_empty() && !s.is_empty() && [465, 587].contains(&port));
        }
    }
}
