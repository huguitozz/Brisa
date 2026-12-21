use anyhow::{Result, bail, ensure};
use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, Row, params};
use serde_json::{Value, json};

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS docs(id INTEGER PRIMARY KEY,title TEXT,html TEXT,preview TEXT,
            updated TEXT,starred INTEGER DEFAULT 0,trash INTEGER DEFAULT 0,rev INTEGER DEFAULT 1);
        CREATE TABLE IF NOT EXISTS history(id INTEGER,rev INTEGER,title TEXT,html TEXT,updated TEXT,PRIMARY KEY(id,rev));")?;
    Ok(())
}

fn summary(row: &Row) -> rusqlite::Result<Value> {
    Ok(
        json!({"id":row.get::<_,i64>("id")?, "title":row.get::<_,String>("title")?,
    "preview":row.get::<_,String>("preview")?,"updated":row.get::<_,String>("updated")?,
    "starred":row.get::<_,bool>("starred")?, "trash":row.get::<_,bool>("trash")?,
    "rev":row.get::<_,i64>("rev")?}),
    )
}

fn one(db: &Connection, id: i64) -> Result<Value> {
    Ok(db.query_row("SELECT * FROM docs WHERE id=?", [id], |row| {
        let mut v = summary(row)?;
        v["html"] = Value::String(row.get("html")?);
        Ok(v)
    })?)
}

pub fn handle(db: &Connection, path: &str, body: Option<&Value>) -> Result<Value> {
    if body.is_none() {
        if path == "/api/docs" {
            let mut s=db.prepare("SELECT id,title,preview,updated,starred,trash,rev FROM docs ORDER BY updated DESC,id DESC")?;
            return Ok(Value::Array(
                s.query_map([], summary)?
                    .collect::<rusqlite::Result<Vec<_>>>()?,
            ));
        }
        if let Some(id) = path.strip_prefix("/api/docs/") {
            return one(db, id.parse()?);
        }
        if let Some(id) = path.strip_prefix("/api/history/") {
            let mut s = db.prepare(
                "SELECT rev,title,html,updated FROM history WHERE id=? ORDER BY rev DESC",
            )?;
            let rows = s.query_map([id.parse::<i64>()?], |r| {
                Ok(json!({
                    "rev":r.get::<_,i64>(0)?,"title":r.get::<_,String>(1)?,
                    "html":r.get::<_,String>(2)?,"updated":r.get::<_,String>(3)?
                }))
            })?;
            return Ok(Value::Array(rows.collect::<rusqlite::Result<Vec<_>>>()?));
        }
        bail!("Ruta de documentos desconocida")
    }
    ensure!(path == "/api/docs", "Ruta incorrecta");
    let b = body.unwrap();
    let id = b["id"].as_i64();
    let old = if let Some(i) = id {
        one(db, i)?
    } else {
        Value::Null
    };
    let field = |key: &str| b.get(key).unwrap_or(&old[key]);
    let title: String = field("title")
        .as_str()
        .unwrap_or("")
        .trim()
        .chars()
        .take(300)
        .collect();
    let title = if title.is_empty() {
        "Documento sin título"
    } else {
        &title
    };
    let html = field("html").as_str().unwrap_or("");
    ensure!(html.len() <= 16_000_000, "El documento supera los 16 MB");
    if id.is_some() && (b.get("html").is_some() || b.get("title").is_some()) {
        ensure!(
            b["rev"] == old["rev"],
            "Conflicto de versión. Copia el texto antes de recargar."
        );
    }
    let changed = old["title"] != title || old["html"] != html;
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, false);
    let time = if changed {
        now.as_str()
    } else {
        old["updated"].as_str().unwrap_or(&now)
    };
    let start: String = html.chars().take(50000).collect();
    let plain = regex::Regex::new("<[^>]*>")?.replace_all(&start, " ");
    let preview: String = html_escape::decode_html_entities(&plain)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(500)
        .collect();
    let flag = |name: &str| field(name) == true || field(name) == 1;
    let key = if let Some(i) = id {
        if changed {
            db.execute(
                "INSERT INTO history SELECT id,rev,title,html,updated FROM docs WHERE id=?",
                [i],
            )?;
            db.execute(
                "DELETE FROM history WHERE id=?1 AND rev<=(SELECT rev-20 FROM docs WHERE id=?1)",
                [i],
            )?;
        }
        db.execute("UPDATE docs SET title=?,html=?,preview=?,updated=?,starred=?,trash=?,rev=rev+? WHERE id=?",
          params![title,html,preview,time,flag("starred"),flag("trash"),changed,i])?;
        i
    } else {
        db.execute(
            "INSERT INTO docs(title,html,preview,updated,starred,trash) VALUES(?,?,?,?,?,?)",
            params![title, html, preview, time, flag("starred"), flag("trash")],
        )?;
        db.last_insert_rowid()
    };
    one(db, key)
}

#[test]
fn versiones() -> Result<()> {
    let db = Connection::open_in_memory()?;
    init(&db)?;
    let save = |v: Value| handle(&db, "/api/docs", Some(&v));
    let first = save(json!({"html":"<p>Prueba &amp; texto</p>"}))?;
    assert_eq!(first["preview"], "Prueba & texto");
    for i in 1..=25 {
        save(json!({"id":1,"rev":i,"html":i.to_string()}))?;
    }
    assert!(save(first).is_err());
    let h = handle(&db, "/api/history/1", None)?;
    assert_eq!(h.as_array().unwrap().len(), 20);
    assert_eq!(h[0]["html"], "24");
    assert_eq!(save(json!({"id":1,"trash":true}))?["html"], "25");
    Ok(())
}
