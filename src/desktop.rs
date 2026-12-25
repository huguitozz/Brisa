//! Notificaciones e icono de bandeja del sistema.
//!
//! Todo es opcional: si el escritorio no ofrece bandeja o notificaciones,
//! Brisa sigue funcionando igual y el contador queda en la ventana.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Open,
    Compose,
    Refresh,
    Quit,
}

fn icon_rgba(unread: usize) -> Vec<u8> {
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
    rgba
}

#[cfg(windows)]
mod platform {
    use super::*;
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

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
    Icon::from_rgba(icon_rgba(unread),32,32).ok()
}
impl Desktop {
    pub fn ready(&self) -> bool { self.tray.is_some() && self.enabled }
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

    pub fn poll(&mut self, _ctx: &eframe::egui::Context) -> Option<TrayAction> {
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

}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use eframe::egui;
    use ksni::{blocking::{Handle, TrayMethods}, menu::StandardItem};
    use std::{sync::{mpsc, Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};

    struct LinuxTray {
        unread: usize,
        actions: mpsc::Sender<TrayAction>,
        ctx: egui::Context,
        available: Arc<AtomicBool>,
    }
    impl LinuxTray {
        fn send(&self, action: TrayAction) {
            let _ = self.actions.send(action);
            self.ctx.request_repaint();
        }
    }
    impl ksni::Tray for LinuxTray {
        fn id(&self) -> String { "brisa".into() }
        fn title(&self) -> String {
            if self.unread == 0 { "Brisa".into() } else { format!("Brisa ({})", self.unread) }
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let mut data = icon_rgba(self.unread);
            for pixel in data.chunks_exact_mut(4) { pixel.rotate_right(1); }
            vec![ksni::Icon { width:32, height:32, data }]
        }
        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip {
                title: self.title(),
                description: format!("{} correos sin leer", self.unread),
                icon_pixmap: self.icon_pixmap(),
                ..Default::default()
            }
        }
        fn activate(&mut self, _:i32, _:i32) { self.send(TrayAction::Open); }
        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            let item = |label: &str, action| StandardItem {
                label: label.to_owned(),
                activate: Box::new(move |this: &mut Self| this.send(action)),
                ..Default::default()
            }.into();
            vec![item("Abrir Brisa", TrayAction::Open), item("Redactar correo", TrayAction::Compose),
                item("Actualizar correo", TrayAction::Refresh), ksni::MenuItem::Separator,
                item("Salir", TrayAction::Quit)]
        }
        fn watcher_offline(&self, _:ksni::OfflineReason) -> bool {
            self.available.store(false, Ordering::Release);
            self.send(TrayAction::Open);
            false
        }
    }

    #[derive(Default)]
    pub struct Desktop {
        starting: bool,
        enabled: bool,
        unread: usize,
        last_unread: usize,
        tray: Option<Handle<LinuxTray>>,
        pending: Option<mpsc::Receiver<Option<Handle<LinuxTray>>>>,
        actions: Option<mpsc::Receiver<TrayAction>>,
        available: Arc<AtomicBool>,
        retry_at: Option<Instant>,
    }
    impl Desktop {
        pub fn waiting_for_host(&mut self, starting:bool) {self.starting=starting;}
        pub fn attach(&mut self,ctx:&egui::Context) {
            if let Some(handle)=&self.tray {
                let ctx=ctx.clone();
                let _=handle.update(move |t|t.ctx=ctx);
            }
        }
        pub fn ready(&self) -> bool {
            self.enabled && self.available.load(Ordering::Acquire)
                && self.tray.as_ref().is_some_and(|handle| !handle.is_closed())
        }
        pub fn set_enabled(&mut self, enabled: bool) {
            if self.enabled == enabled { return; }
            self.enabled = enabled;
            self.retry_at = None;
            if !enabled {
                self.available.store(false, Ordering::Release);
                if let Some(tray) = self.tray.take() { let _ = tray.shutdown(); }
                // A background registration may still be pending; the receiver
                // is dropped and that worker shuts down its handle on send failure.
                self.pending = None;
                self.actions = None;
            }
        }
        pub fn set_unread(&mut self, unread: usize) { self.unread = unread; }
        pub fn poll(&mut self, ctx: &egui::Context) -> Option<TrayAction> {
            if !self.enabled { return None; }
            if let Some(tray) = &self.tray {
                if tray.is_closed() {
                    self.tray = None;
                    self.available.store(false, Ordering::Release);
                    self.retry_at = Some(Instant::now() + Duration::from_secs(if self.starting {2} else {30}));
                    ctx.request_repaint_after(Duration::from_secs(30));
                    return Some(TrayAction::Open);
                }
            }
            if let Some(rx) = &self.pending {
                match rx.try_recv() {
                    Ok(Some(handle)) => {
                        self.tray = Some(handle);
                        self.pending = None;
                    }
                    Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                        self.pending = None;
                        self.available.store(false, Ordering::Release);
                        self.retry_at = Some(Instant::now() + Duration::from_secs(if self.starting {2} else {30}));
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            if self.tray.is_none() && self.pending.is_none() {
                if self.retry_at.is_none_or(|t| Instant::now() >= t) {
                    let (tx, rx) = mpsc::channel();
                    let (actions, action_rx) = mpsc::channel();
                    self.actions = Some(action_rx);
                    self.pending = Some(rx);
                    // Each registration owns its own readiness flag.
                    self.available = Arc::new(AtomicBool::new(false));
                    self.last_unread = self.unread;
                    let tray = LinuxTray { unread: self.unread, actions, ctx: ctx.clone(), available: self.available.clone() };
                    let ctx = ctx.clone();
                    let available = self.available.clone();
                    std::thread::spawn(move || {
                        let handle = tray.spawn().ok();
                        if handle.is_some() { available.store(true, Ordering::Release); }
                        if let Err(mpsc::SendError(Some(handle))) = tx.send(handle) {
                            let _ = handle.shutdown();
                        }
                        ctx.request_repaint();
                    });
                } else {
                    ctx.request_repaint_after(Duration::from_secs(30));
                }
            }
            if self.ready() && self.last_unread != self.unread {
                if let Some(handle) = &self.tray {
                    let unread = self.unread;
                    let _ = handle.update(|tray| tray.unread = unread);
                    self.last_unread = unread;
                }
            }
            self.actions.as_ref()?.try_recv().ok()
        }
    }
    impl Drop for Desktop {
        fn drop(&mut self) {
            if let Some(handle) = self.tray.take() { let _ = handle.shutdown(); }
        }
    }
}
#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::*;
    #[derive(Default)]
    pub struct Desktop;
    impl Desktop {
        pub fn ready(&self) -> bool { false }
        pub fn set_enabled(&mut self, _: bool) {}
        pub fn set_unread(&mut self, _: usize) {}
        pub fn poll(&mut self, _: &eframe::egui::Context) -> Option<TrayAction> { None }
    }
}
pub use platform::Desktop;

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
