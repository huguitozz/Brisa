//! Planificador de correo: sincronización IMAP, envíos programados,
//! pospuestos y recordatorios. El trabajo de red va en segundo plano.

use anyhow::Result;
use eframe::egui;
use rusqlite::Connection;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(120);
type Report = Result<Value>;

struct Job {
    user: String,
    kind: JobKind,
    rx: mpsc::Receiver<Report>,
    progress: mpsc::Receiver<()>,
}

#[derive(Clone, Copy, PartialEq)]
enum JobKind {
    Sync,
    Send(i64),
}

#[derive(Default)]
pub struct Scheduler {
    next: BTreeMap<String, Instant>,
    retry: BTreeMap<String, usize>,
    restore_at: Option<Instant>,
    restore_attempts: usize,
    restore_rx: Option<mpsc::Receiver<Vec<crate::setup::Account>>>,
    repeat: bool,
    pub status: BTreeMap<String, String>,
    job: Option<Job>,
    scan: Option<Instant>,
    due_scan: Option<Instant>,
    pub events: Vec<Value>,
}

impl Scheduler {
    pub fn on_launch(autostart: bool) -> Self {
        let mut scheduler = Self::default();
        if autostart {
            scheduler.restore_at = Some(Instant::now() + Duration::from_secs(5));
        }
        scheduler
    }

    // El llavero puede tardar en desbloquearse al entrar en el escritorio.
    // Consultarlo fuera de la interfaz y volver a verificar la cuenta al terminar.
    fn restore(&mut self, ctx: &egui::Context, db: &Connection, path: &Path, now: Instant) -> bool {
        if let Some(rx) = &self.restore_rx {
            let accounts = match rx.try_recv() {
                Ok(accounts) => accounts,
                Err(mpsc::TryRecvError::Disconnected) => Vec::new(),
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(500));
                    return false;
                }
            };
            self.restore_rx = None;
            let mut changed = false;
            for account in accounts {
                let allowed = db
                    .query_row(
                        "SELECT remember_secret=1 FROM profiles WHERE email=?",
                        [&account.email],
                        |r| r.get::<_, bool>(0),
                    )
                    .unwrap_or(false);
                if allowed && crate::setup::session(&account.email).is_none() {
                    crate::setup::remember_session(account);
                    self.scan = None;
                    changed = true;
                }
            }
            if self.restore_attempts < 3 {
                self.restore_at =
                    Some(now + Duration::from_secs(10 * self.restore_attempts as u64));
                ctx.request_repaint_after(Duration::from_secs(10 * self.restore_attempts as u64));
            }
            return changed;
        }
        let Some(at) = self.restore_at else {
            return false;
        };
        if now < at {
            ctx.request_repaint_after(at - now);
            return false;
        }
        self.restore_at = None;
        let missing: Vec<String> = db
            .prepare("SELECT email FROM profiles WHERE remember_secret=1")
            .and_then(|mut s| {
                s.query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap_or_default()
            .into_iter()
            .filter(|e| crate::setup::session(e).is_none())
            .collect();
        if missing.is_empty() {
            return false;
        }
        self.restore_attempts += 1;
        let (tx, rx) = mpsc::channel();
        self.restore_rx = Some(rx);
        let path = path.to_owned();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let mut accounts = Vec::new();
            if let Ok(conn) =
                Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            {
                for email in missing {
                    if let Ok(Some(a)) = crate::account::load_config(&conn, &email) {
                        if (a.oauth()
                            && (!a.refresh_token.is_empty() || !a.access_token.is_empty()))
                            || (!a.oauth() && !a.password.is_empty())
                        {
                            accounts.push(a);
                        }
                    }
                }
            }
            let _ = tx.send(accounts);
            wake.request_repaint();
        });
        ctx.request_repaint_after(Duration::from_millis(500));
        false
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub fn refresh(&mut self, me: &str) {
        if self
            .job
            .as_ref()
            .is_some_and(|job| job.kind == JobKind::Sync && (me == "*" || job.user == me))
        {
            self.repeat = true;
        }
        if me == "*" {
            self.next.clear();
            self.scan = None;
            return;
        }
        self.next.remove(me);
        self.scan = None;
    }

    fn due(&self, accounts: &[String], now: Instant) -> Option<String> {
        accounts
            .iter()
            .filter(|account| self.next.get(*account).is_none_or(|time| *time <= now))
            .min_by_key(|account| self.next.get(*account))
            .cloned()
    }

    fn finish(&mut self, user: String, kind: JobKind, report: Report, now: Instant) -> bool {
        if kind == JobKind::Sync {
            if std::mem::take(&mut self.repeat) {
                self.next.insert(user.clone(), now);
            } else {
                self.next.insert(user.clone(), now + INTERVAL);
            }
        }
        self.scan = None;
        match report {
            Ok(value) => {
                if kind == JobKind::Sync {
                    self.retry.remove(&user);
                }
                let changed = value["changed"].as_u64().unwrap_or_default();
                let count = value["count"].as_u64().unwrap_or_default();
                let skipped = value["skipped"].as_u64().unwrap_or_default();
                let errors = value["errors"].as_array().map(Vec::len).unwrap_or_default();
                if let Some(notifications) = value["notifications"].as_array() {
                    self.events.extend(notifications.iter().cloned());
                }
                let time = chrono::Local::now().format("%H:%M").to_string();
                let message = if value["cancelled_deletes"].as_u64().unwrap_or(0) > 0 {
                    format!("{time} · Borrado sin UID cancelado. Revisa la papelera.")
                } else if errors > 0 {
                    if errors == 1 {
                        format!("{time} · 1 incidencia")
                    } else {
                        format!("{time} · {errors} incidencias")
                    }
                } else if skipped > 0 {
                    format!("{time} · {skipped} omitidos")
                } else if count == 1 {
                    format!("{time} · 1 nuevo")
                } else if count > 0 {
                    format!("{time} · {count} nuevos")
                } else {
                    format!("Al día · {time}")
                };
                self.status.insert(user, message);
                changed > 0 || matches!(kind, JobKind::Send(_) | JobKind::Sync)
            }
            Err(error) => {
                if kind == JobKind::Sync && error.is::<crate::imap::NetworkUnavailable>() {
                    let attempts = self.retry.entry(user.clone()).or_default();
                    if let Some(delay) = [5, 10, 20, 40].get(*attempts).copied() {
                        *attempts += 1;
                        self.next
                            .insert(user.clone(), now + Duration::from_secs(delay));
                        self.status
                            .insert(user, format!("Esperando conexión · reintento en {delay} s"));
                        return false;
                    }
                }
                self.status.insert(
                    user,
                    if matches!(kind, JobKind::Send(_)) {
                        format!("No se pudo enviar: {error}")
                    } else {
                        format!("Error IMAP · {error}")
                    },
                );
                matches!(kind, JobKind::Send(_))
            }
        }
    }

    fn accounts(db: &Connection) -> Vec<String> {
        let Ok(mut stmt) = db.prepare("SELECT email FROM profiles") else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
            return Vec::new();
        };
        rows.flatten()
            .filter(|account| crate::imap::enabled(account))
            .collect()
    }

    fn spawn(&mut self, ctx: &egui::Context, path: &Path, user: String, kind: JobKind) {
        let (tx, rx) = mpsc::channel();
        let (notify, progress) = mpsc::channel();
        self.job = Some(Job {
            progress,
            user: user.clone(),
            kind,
            rx,
        });
        if kind == JobKind::Sync {
            self.status.insert(user.clone(), "Sincronizando…".into());
        }
        let path = path.to_owned();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| -> Report {
                let conn =
                    Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                conn.busy_timeout(Duration::from_secs(8))?;
                conn.execute_batch("PRAGMA foreign_keys=ON;")?;
                match kind {
                    JobKind::Sync => crate::imap::sync(&conn, &user, &|| {
                        let _ = notify.send(());
                        ctx.request_repaint();
                    }),
                    JobKind::Send(id) => crate::mail::send_stored(&conn, id),
                }
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub fn tick(&mut self, ctx: &egui::Context, db: &Connection, path: &Path) -> bool {
        let now = Instant::now();
        let mut dirty = self.restore(ctx, db, path, now);
        if let Some(job) = self.job.take() {
            let result = match job.rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(anyhow::anyhow!("Trabajo de correo interrumpido"))
                }
                Err(mpsc::TryRecvError::Empty) => {
                    let changed = job.progress.try_iter().count() > 0;
                    self.job = Some(job);
                    ctx.request_repaint_after(Duration::from_secs(1));
                    return changed || dirty;
                }
            };
            dirty |= self.finish(job.user, job.kind, result, now);
        }

        // No despachar envíos programados antes de recuperar las credenciales.
        if self.restore_rx.is_some() || (self.restore_attempts == 0 && self.restore_at.is_some()) {
            return dirty;
        }

        // Pospuestos, recordatorios y envíos vencidos se revisan cada 5 s.
        if self.due_scan.is_none_or(|time| time <= now) {
            self.due_scan = Some(now + Duration::from_secs(5));
            if let Ok(due) = crate::mail::process_due(db) {
                if let Some(events) = due["events"].as_array() {
                    if !events.is_empty() {
                        dirty = true;
                        self.events.extend(events.iter().cloned());
                    }
                }
                if self.job.is_none() {
                    if let Some(id) = due["scheduled"]
                        .as_array()
                        .and_then(|items| items.first())
                        .and_then(Value::as_i64)
                    {
                        let owner = db
                            .query_row("SELECT owner FROM messages WHERE id=?", [id], |r| {
                                r.get::<_, String>(0)
                            })
                            .unwrap_or_default();
                        self.spawn(ctx, path, owner, JobKind::Send(id));
                        return dirty;
                    }
                }
            }
        }

        if let Some(at) = self.scan.filter(|time| *time > now) {
            ctx.request_repaint_after(at - now);
            return dirty;
        }
        let accounts = Self::accounts(db);
        if let Some(user) = self.due(&accounts, now) {
            self.spawn(ctx, path, user, JobKind::Sync);
        } else {
            let at = accounts
                .iter()
                .filter_map(|account| self.next.get(account))
                .min()
                .copied()
                .unwrap_or(now + INTERVAL);
            self.scan = Some(at);
            ctx.request_repaint_after(at.saturating_duration_since(now));
        }
        dirty
    }
}

#[test]
fn periodicidad_y_reintento() {
    let mut scheduler = Scheduler::default();
    let now = Instant::now();
    let accounts = vec!["a".into(), "b".into()];
    assert_eq!(scheduler.due(&accounts, now).as_deref(), Some("a"));
    assert!(scheduler.finish(
        "a".into(),
        JobKind::Sync,
        Ok(serde_json::json!({"count":2,"changed":2,"skipped":0,"errors":[],"notifications":[]})),
        now
    ));
    assert_eq!(scheduler.due(&accounts, now).as_deref(), Some("b"));
    assert!(!scheduler.finish(
        "b".into(),
        JobKind::Sync,
        Err(anyhow::anyhow!("sin red")),
        now
    ));
    assert!(
        scheduler
            .due(&accounts, now + Duration::from_secs(119))
            .is_none()
    );
    assert!(scheduler.due(&accounts, now + INTERVAL).is_some());
    scheduler.refresh("b");
    assert_eq!(scheduler.due(&accounts, now).as_deref(), Some("b"));
}

#[test]
fn refresh_during_sync_is_coalesced() {
    let mut s = Scheduler::default();
    let now = Instant::now();
    s.job = Some(Job {
        user: "a".into(),
        kind: JobKind::Sync,
        rx: mpsc::channel().1,
        progress: mpsc::channel().1,
    });
    s.refresh("*");
    s.refresh("a");
    s.job = None;
    s.finish("a".into(), JobKind::Sync, Ok(serde_json::json!({})), now);
    assert_eq!(s.due(&["a".into()], now).as_deref(), Some("a"));
    s.finish("a".into(), JobKind::Sync, Ok(serde_json::json!({})), now);
    assert_eq!(s.due(&["a".into()], now), None);
}

#[test]
fn retry_network_but_not_authentication() {
    let now = Instant::now();
    let mut s = Scheduler::default();
    let a = "test".to_owned();
    for seconds in [5, 10, 20, 40, 120] {
        let result = Err(anyhow::anyhow!("DNS").context(crate::imap::NetworkUnavailable));
        s.finish(a.clone(), JobKind::Sync, result, now);
        assert_eq!(s.next[&a], now + Duration::from_secs(seconds));
    }
    s.finish(a.clone(), JobKind::Sync, Ok(serde_json::json!({})), now);
    assert!(s.retry.is_empty());
    s.finish(
        a.clone(),
        JobKind::Sync,
        Err(anyhow::anyhow!("Acceso rechazado")),
        now,
    );
    assert!(s.status[&a].contains("Acceso rechazado"));
    assert_eq!(s.next[&a], now + INTERVAL);
}

#[test]
fn launch_waits_and_respects_forgotten_accounts() {
    let mut scheduler = Scheduler::on_launch(true);
    let ctx = egui::Context::default();
    let db = Connection::open_in_memory().unwrap();
    crate::mail::init(&db).unwrap();
    let path = Path::new("unused");
    let now = Instant::now();
    assert!(scheduler.restore_at.unwrap() > now);
    assert!(!scheduler.restore(&ctx, &db, path, now));
    assert!(scheduler.restore_rx.is_none());
    let email = "brisa-test-restore@example.invalid";
    db.execute(
        "INSERT INTO profiles(email,remember_secret) VALUES(?,0)",
        [email],
    )
    .unwrap();
    let (tx, rx) = mpsc::channel();
    scheduler.restore_rx = Some(rx);
    scheduler.restore_attempts = 1;
    tx.send(vec![crate::setup::Account {
        email: email.into(),
        ..Default::default()
    }])
    .unwrap();
    assert!(!scheduler.restore(&ctx, &db, path, now));
    assert!(crate::setup::session(email).is_none());
    assert_eq!(scheduler.restore_at, Some(now + Duration::from_secs(10)));
    assert!(Scheduler::on_launch(false).restore_at.is_none());
}
