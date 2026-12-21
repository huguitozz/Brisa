#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Gmail,
    Outlook,
    Enterprise,
    Yahoo,
    Apple,
    Gmx,
    Mail,
    Aol,
    Manual,
}
use Provider::*;
pub const OPTIONS: [Provider; 9] = [
    Gmail, Outlook, Enterprise, Yahoo, Apple, Gmx, Mail, Aol, Manual,
];
impl Provider {
    pub fn detect(input: &str) -> Self {
        let Some((_, domain)) = input.trim().rsplit_once('@') else {
            return Manual;
        };
        match domain.to_ascii_lowercase().as_str() {
            "gmail.com" | "googlemail.com" => Gmail,
            "outlook.com" | "outlook.es" | "outlook.de" | "outlook.fr" | "outlook.pt"
            | "outlook.it" | "hotmail.com" | "hotmail.es" | "hotmail.co.uk" | "hotmail.fr"
            | "hotmail.de" | "hotmail.it" | "live.com" | "live.es" | "live.co.uk" | "msn.com" => {
                Outlook
            }
            d if d.ends_with(".onmicrosoft.com") => Enterprise,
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
            Outlook => "Outlook / Hotmail",
            Enterprise => "Microsoft 365",
            Yahoo => "Yahoo Mail",
            Apple => "iCloud Mail",
            Gmx => "GMX",
            Aol => "AOL Mail",
            Mail => "mail.com",
            Manual => "Configuración manual",
        }
    }
    pub fn oauth(self) -> bool {
        matches!(self, Outlook | Enterprise)
    }
    pub fn servers(self) -> (&'static str, &'static str, u16) {
        match self {
            Gmail => ("imap.gmail.com", "smtp.gmail.com", 465),
            Outlook => ("outlook.office365.com", "smtp-mail.outlook.com", 587),
            Enterprise => ("outlook.office365.com", "smtp.office365.com", 587),
            Yahoo => ("imap.mail.yahoo.com", "smtp.mail.yahoo.com", 465),
            Apple => ("imap.mail.me.com", "smtp.mail.me.com", 587),
            Gmx => ("imap.gmx.com", "mail.gmx.com", 587),
            Aol => ("imap.aol.com", "smtp.aol.com", 465),
            Mail => ("imap.mail.com", "smtp.mail.com", 587),
            Manual => ("", "", 465),
        }
    }
    pub fn help(self) -> (&'static str, &'static str) {
        match self {
            Gmail => (
                "Activa la verificación en dos pasos de Google y genera una contraseña de aplicación para Brisa. Si tu cuenta no ofrece esta opción, usa el modo sin conexión.",
                "https://myaccount.google.com/apppasswords",
            ),
            Outlook => (
                "En Outlook web activa IMAP en Configuración → Correo → Reenvío e IMAP. Introduce el ID público de Brisa y autoriza el acceso en Microsoft. Consulta la guía de Inicio para registrar la aplicación.",
                "https://support.microsoft.com/es-es/outlook/pop-imap-and-smtp-settings-for-outlook-com",
            ),
            Enterprise => (
                "Tu organización debe permitir IMAP y SMTP AUTH. Solicita el ID de cliente de Brisa al administrador y autoriza la cuenta en el navegador.",
                "https://learn.microsoft.com/es-es/exchange/client-developer/legacy-protocols/how-to-authenticate-an-imap-pop-smtp-application-by-using-oauth",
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
        ("x@hotmail.es", Outlook),
        ("a@live.com", Outlook),
        ("a@empresa.onmicrosoft.com", Enterprise),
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
