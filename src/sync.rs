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
    progress:mpsc::Receiver<()>,
}

#[derive(Clone, Copy, PartialEq)]
enum JobKind {
    Sync,
    Send(i64),
}

#[derive(Default)]
pub struct Scheduler {
    next: BTreeMap<String, Instant>,
    repeat:bool,
    pub status: BTreeMap<String, String>,
    job: Option<Job>,
    scan: Option<Instant>,
    due_scan: Option<Instant>,
    pub events: Vec<Value>,
}

impl Scheduler {
    pub fn busy(&self) -> bool { self.job.is_some() }
    pub fn refresh(&mut self, me: &str) {
        if self.job.as_ref().is_some_and(|job| job.kind==JobKind::Sync && (me=="*" || job.user==me)) {
            self.repeat=true;
        }
        if me=="*" {
            self.next.clear();
            self.scan=None;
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
                self.next.insert(user.clone(),now);
            } else {
                self.next.insert(user.clone(), now + INTERVAL);
            }
        }
        self.scan = None;
        match report {
            Ok(value) => {
                let changed = value["changed"].as_u64().unwrap_or_default();
                let count = value["count"].as_u64().unwrap_or_default();
                let skipped = value["skipped"].as_u64().unwrap_or_default();
                let errors = value["errors"].as_array().map(Vec::len).unwrap_or_default();
                if let Some(notifications) = value["notifications"].as_array() {
                    self.events.extend(notifications.iter().cloned());
                }
                let time = chrono::Local::now().format("%H:%M").to_string();
                let message = if value["cancelled_deletes"].as_u64().unwrap_or(0)>0 {
                    format!("{time} · Borrado sin UID cancelado. Revisa la papelera.")
                } else if errors > 0 {
                    if errors==1 {format!("{time} · 1 incidencia")} else {format!("{time} · {errors} incidencias")}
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

    fn spawn(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        user: String,
        kind: JobKind,
    ) {
        let (tx, rx) = mpsc::channel();
        let (notify,progress)=mpsc::channel();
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
                let conn = Connection::open_with_flags(
                    path,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
                )?;
                conn.busy_timeout(Duration::from_secs(8))?;
                conn.execute_batch("PRAGMA foreign_keys=ON;")?;
                match kind {
                    JobKind::Sync => crate::imap::sync(&conn, &user, &|| {let _=notify.send(());ctx.request_repaint();}),
                    JobKind::Send(id) => crate::mail::send_stored(&conn, id),
                }
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub fn tick(&mut self, ctx: &egui::Context, db: &Connection, path: &Path) -> bool {
        let now = Instant::now();
        let mut dirty = false;
        if let Some(job) = self.job.take() {
            let result = match job.rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(anyhow::anyhow!("Trabajo de correo interrumpido"))
                }
                Err(mpsc::TryRecvError::Empty) => {
                    let changed=job.progress.try_iter().count()>0;
                    self.job = Some(job);
                    ctx.request_repaint_after(Duration::from_secs(1));
                    return changed;
                }
            };
            dirty = self.finish(job.user, job.kind, result, now);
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
    assert!(scheduler.due(&accounts, now + Duration::from_secs(119)).is_none());
    assert!(scheduler.due(&accounts, now + INTERVAL).is_some());
    scheduler.refresh("b");
    assert_eq!(scheduler.due(&accounts, now).as_deref(), Some("b"));
}

#[test]
fn refresh_during_sync_is_coalesced() {
    let mut s=Scheduler::default();
    let now=Instant::now();
    s.job=Some(Job{user:"a".into(),kind:JobKind::Sync,rx:mpsc::channel().1,progress:mpsc::channel().1});
    s.refresh("*");
    s.refresh("a");
    s.job=None;
    s.finish("a".into(),JobKind::Sync,Ok(serde_json::json!({})),now);
    assert_eq!(s.due(&["a".into()],now).as_deref(),Some("a"));
    s.finish("a".into(),JobKind::Sync,Ok(serde_json::json!({})),now);
    assert_eq!(s.due(&["a".into()],now),None);
}
