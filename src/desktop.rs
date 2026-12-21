//! Notificaciones e icono de bandeja del sistema.
//!
//! Todo es opcional: si el escritorio no ofrece bandeja o notificaciones,
//! Brisa sigue funcionando igual y el contador queda en la ventana.

use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Open,
    Compose,
    Refresh,
    Quit,
}

pub struct Desktop {
    tray: Option<TrayIcon>,
    unread: usize,
    enabled: bool,
}

impl Default for Desktop {
    fn default() -> Self {
        Self {
            tray: None,
            unread: 0,
            enabled: false,
        }
    }
}

fn tray_icon(unread: usize) -> Option<Icon> {
    // Icono sencillo generado en memoria: sobre azul y punto rojo si hay
    // correo sin leer. No depende de archivos externos.
    let size = 32u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            let envelope = (4..28).contains(&x) && (8..25).contains(&y);
            let flap = envelope
                && ((x as i32 - 16).abs() + (y as i32 - 8) * 2).abs() < 3
                && y < 18;
            let badge = unread > 0 && (x as i32 - 25).pow(2) + (y as i32 - 7).pow(2) <= 36;
            let color = if badge {
                [220, 48, 48, 255]
            } else if flap {
                [255, 255, 255, 255]
            } else if envelope {
                [36, 92, 229, 255]
            } else {
                [0, 0, 0, 0]
            };
            rgba[i..i + 4].copy_from_slice(&color);
        }
    }
    Icon::from_rgba(rgba, size, size).ok()
}

impl Desktop {
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.tray = None;
        }
    }

    pub fn ensure_tray(&mut self) {
        if !self.enabled || self.tray.is_some() {
            return;
        }
        let menu = Menu::new();
        let open = MenuItem::with_id("brisa-open", "Abrir Brisa", true, None);
        let compose = MenuItem::with_id("brisa-compose", "Redactar correo", true, None);
        let refresh = MenuItem::with_id("brisa-refresh", "Actualizar correo", true, None);
        let quit = MenuItem::with_id("brisa-quit", "Salir", true, None);
        let _ = menu.append(&open);
        let _ = menu.append(&compose);
        let _ = menu.append(&refresh);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&quit);
        let mut builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Brisa")
            .with_menu_on_left_click(false);
        if let Some(icon) = tray_icon(self.unread) {
            builder = builder.with_icon(icon);
        }
        self.tray = builder.build().ok();
    }

    pub fn set_unread(&mut self, unread: usize) {
        if unread == self.unread && self.tray.is_some() {
            return;
        }
        self.unread = unread;
        self.ensure_tray();
        if let Some(tray) = &self.tray {
            let tooltip = if unread == 0 {
                "Brisa".to_owned()
            } else if unread == 1 {
                "Brisa · 1 correo sin leer".to_owned()
            } else {
                format!("Brisa · {unread} correos sin leer")
            };
            let _ = tray.set_tooltip(Some(tooltip));
            let _ = tray.set_icon(tray_icon(unread));
        }
    }

    pub fn poll(&mut self) -> Option<TrayAction> {
        self.ensure_tray();
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            return Some(match event.id().0.as_str() {
                "brisa-compose" => TrayAction::Compose,
                "brisa-refresh" => TrayAction::Refresh,
                "brisa-quit" => TrayAction::Quit,
                _ => TrayAction::Open,
            });
        }
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            let clicked = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            );
            if clicked {
                return Some(TrayAction::Open);
            }
        }
        None
    }
}

pub fn notify(title: &str, body: &str) {
    let title = title.chars().take(120).collect::<String>();
    let body = body.chars().take(300).collect::<String>();
    std::thread::spawn(move || {
        let _ = notify_rust::Notification::new()
            .appname("Brisa")
            .summary(&title)
            .body(&body)
            .icon("mail-unread")
            .show();
    });
}
