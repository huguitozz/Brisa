//! Sondeo en segundo plano. La cuenta de cada descarga queda fijada al iniciarla.
use anyhow::Result;
use eframe::egui;
use rusqlite::Connection;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(120);
type Report = Result<(u64, u64)>;
struct Job {
    user: String,
    rx: mpsc::Receiver<Report>,
}
#[derive(Default)]
pub struct Scheduler {
    next: BTreeMap<String, Instant>,
    pub status: BTreeMap<String, String>,
    job: Option<Job>,
    scan: Option<Instant>,
}
impl Scheduler {
    pub fn refresh(&mut self, me: &str) {
        if self.job.as_ref().is_some_and(|j| j.user == me) {
            return;
        }
        self.next.remove(me);
        self.scan = None;
    }
    fn due(&self, accounts: &[String], now: Instant) -> Option<String> {
        accounts
            .iter()
            .filter(|a| self.next.get(*a).is_none_or(|t| *t <= now))
            .min_by_key(|a| self.next.get(*a))
            .cloned()
    }
    fn finish(&mut self, user: String, report: Report, now: Instant) -> bool {
        self.next.insert(user.clone(), now + INTERVAL);
        let mut dirty = false;
        let message = match report {
            Ok((count, skipped)) => {
                dirty = count > 0;
                let time = chrono::Local::now().format("%H:%M").to_string();
                if skipped > 0 {
                    format!("{time} · {skipped} omitidos")
                } else if count == 1 {
                    format!("{time} · 1 nuevo")
                } else if count > 0 {
                    format!("{time} · {count} nuevos")
                } else {
                    format!("Al día · {time}")
                }
            }
            Err(_) => "Error IMAP · reintento en 2 min".into(),
        };
        self.status.insert(user, message);
        self.scan = None;
        dirty
    }
    pub fn tick(&mut self, ctx: &egui::Context, db: &Connection, path: &Path) -> bool {
        let now = Instant::now();
        let mut dirty = false;
        if let Some(job) = self.job.take() {
            let result = match job.rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(anyhow::anyhow!("Descarga interrumpida"))
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.job = Some(job);
                    ctx.request_repaint_after(Duration::from_secs(1));
                    return false;
                }
            };
            dirty = self.finish(job.user, result, now);
        }
        if let Some(at) = self.scan.filter(|t| *t > now) {
            ctx.request_repaint_after(at - now);
            return dirty;
        }
        let list = (|| -> Result<Vec<String>> {
            let mut stmt = db.prepare("SELECT email FROM profiles")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })()
        .unwrap_or_default();
        let accounts: Vec<_> = list
            .into_iter()
            .filter(|a| crate::imap::enabled(a))
            .collect();
        if let Some(user) = self.due(&accounts, now) {
            let (tx, rx) = mpsc::channel();
            self.status.insert(user.clone(), "Sincronizando…".into());
            self.job = Some(Job {
                user: user.clone(),
                rx,
            });
            let path = path.to_owned();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let result = (|| -> Report {
                    let conn = Connection::open_with_flags(
                        path,
                        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
                    )?;
                    conn.busy_timeout(Duration::from_secs(8))?;
                    let r = crate::imap::sync(&conn, &user)?;
                    Ok((
                        r["count"].as_u64().unwrap_or(0),
                        r["skipped"].as_u64().unwrap_or(0),
                    ))
                })();
                let _ = tx.send(result);
                ctx.request_repaint();
            });
        } else {
            let at = accounts
                .iter()
                .filter_map(|a| self.next.get(a))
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
    let mut s = Scheduler::default();
    let now = Instant::now();
    let accounts = vec!["a".into(), "b".into()];
    assert_eq!(s.due(&accounts, now).as_deref(), Some("a"));
    assert!(s.finish("a".into(), Ok((2, 0)), now));
    assert_eq!(s.due(&accounts, now).as_deref(), Some("b"));
    assert!(!s.finish("b".into(), Err(anyhow::anyhow!("sin red")), now));
    assert!(s.due(&accounts, now + Duration::from_secs(119)).is_none());
    assert!(s.due(&accounts, now + INTERVAL).is_some());
    s.refresh("b");
    assert_eq!(s.due(&accounts, now).as_deref(), Some("b"));
}
