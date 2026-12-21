use anyhow::{Result, bail, ensure};
use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, Row, params};
use serde_json::{Value, json};

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS docs(id INTEGER PRIMARY KEY,title TEXT,html TEXT,preview TEXT,
            updated TEXT,starred INTEGER DEFAULT 0,trash INTEGER DEFAULT 0,rev INTEGER DEFAULT 1);
        CREATE TABLE IF NOT EXISTS history(id INTEGER,rev INTEGER,title TEXT,html TEXT,updated TEXT,PRIMARY KEY(id,rev));
        CREATE TABLE IF NOT EXISTS doc_templates(id INTEGER PRIMARY KEY,name TEXT,description TEXT DEFAULT '',html TEXT,updated TEXT);
        CREATE TABLE IF NOT EXISTS personal_dictionary(word TEXT PRIMARY KEY,created TEXT);
        CREATE TABLE IF NOT EXISTS doc_settings(key TEXT PRIMARY KEY,value TEXT);",
    )?;
    // Migraciones aditivas para bases 1.5.
    let columns = {
        let mut stmt = db.prepare("PRAGMA table_info(docs)")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (name, definition) in [
        ("folder", "TEXT DEFAULT ''"),
        ("tags", "TEXT DEFAULT ''"),
        ("created", "TEXT DEFAULT ''"),
        ("author", "TEXT DEFAULT ''"),
        ("description", "TEXT DEFAULT ''"),
        ("plain", "TEXT DEFAULT ''"),
    ] {
        if !columns.iter().any(|column| column == name) {
            db.execute_batch(&format!("ALTER TABLE docs ADD COLUMN {name} {definition};"))?;
        }
    }
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS docs_folder ON docs(folder,trash,updated DESC);
         CREATE INDEX IF NOT EXISTS docs_updated ON docs(trash,updated DESC);
         UPDATE docs SET created=updated WHERE coalesce(created,'')='';",
    )?;
    // Índice de texto completo cuando SQLite lo ofrece; la búsqueda tiene
    // reserva con LIKE sobre `plain`, así que no es imprescindible.
    let _ = db.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS docs_fts USING fts5(title,plain,content='docs',content_rowid='id');",
    );
    // Pobla el índice con documentos anteriores a FTS5.
    let _ = db.execute_batch(
        "INSERT INTO docs_fts(rowid,title,plain)          SELECT id,title,plain FROM docs          WHERE id NOT IN (SELECT rowid FROM docs_fts);",
    );
    Ok(())
}

fn summary(row: &Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id":row.get::<_,i64>("id")?,
        "title":row.get::<_,String>("title")?,
        "preview":row.get::<_,String>("preview")?,
        "updated":row.get::<_,String>("updated")?,
        "created":row.get::<_,String>("created").unwrap_or_default(),
        "starred":row.get::<_,bool>("starred")?,
        "trash":row.get::<_,bool>("trash")?,
        "rev":row.get::<_,i64>("rev")?,
        "folder":row.get::<_,String>("folder").unwrap_or_default(),
        "tags":row.get::<_,String>("tags").unwrap_or_default(),
        "author":row.get::<_,String>("author").unwrap_or_default(),
        "description":row.get::<_,String>("description").unwrap_or_default(),
        "words":row.get::<_,String>("plain").unwrap_or_default().split_whitespace().count(),
    }))
}

fn one(db: &Connection, id: i64) -> Result<Value> {
    Ok(db.query_row("SELECT * FROM docs WHERE id=?", [id], |row| {
        let mut v = summary(row)?;
        v["html"] = Value::String(row.get("html")?);
        v["plain"] = Value::String(row.get("plain").unwrap_or_default());
        Ok(v)
    })?)
}

fn plain_text(html: &str) -> String {
    let without_comments = regex::Regex::new(r"(?s)<!--.*?-->")
        .unwrap()
        .replace_all(html, " ");
    let plain = regex::Regex::new(r"<[^>]*>")
        .unwrap()
        .replace_all(&without_comments, " ");
    html_escape::decode_html_entities(&plain)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn clean(value: &Value, max: usize) -> String {
    value
        .as_str()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(max)
        .collect()
}

fn templates(db: &Connection) -> Result<Value> {
    let mut stmt = db.prepare(
        "SELECT id,name,description,html,updated FROM doc_templates ORDER BY name COLLATE NOCASE",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(json!({
            "id":row.get::<_,i64>(0)?,"name":row.get::<_,String>(1)?,
            "description":row.get::<_,String>(2)?,"html":row.get::<_,String>(3)?,
            "updated":row.get::<_,String>(4)?
        }))
    })?;
    Ok(Value::Array(rows.collect::<rusqlite::Result<Vec<_>>>()?))
}

fn dictionary(db: &Connection) -> Result<Value> {
    let mut stmt = db.prepare("SELECT word FROM personal_dictionary ORDER BY word COLLATE NOCASE")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    Ok(Value::Array(
        rows.collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .map(Value::String)
            .collect(),
    ))
}

pub fn handle(db: &Connection, path: &str, body: Option<&Value>) -> Result<Value> {
    if body.is_none() {
        if path == "/api/docs" {
            let mut stmt = db.prepare(
                "SELECT id,title,preview,updated,created,starred,trash,rev,folder,tags,author,description,plain \
                 FROM docs ORDER BY updated DESC,id DESC",
            )?;
            return Ok(Value::Array(
                stmt.query_map([], summary)?
                    .collect::<rusqlite::Result<Vec<_>>>()?,
            ));
        }
        if path == "/api/doc-templates" {
            return templates(db);
        }
        if path == "/api/personal-dict" {
            return dictionary(db);
        }
        if let Some(query) = path.strip_prefix("/api/docs-search/") {
            let query = query.trim().to_lowercase();
            ensure!(!query.is_empty(), "Búsqueda vacía");
            // FTS5 primero (rápido en bibliotecas grandes); LIKE como reserva
            // para acentos y consultas que FTS no resuelva.
            let fts_query = format!("\"{}\"*", query.replace('"', ""));
            if let Ok(mut stmt) = db.prepare(
                "SELECT d.id,d.title,d.preview,d.updated,d.created,d.starred,d.trash,d.rev,d.folder,d.tags,d.author,d.description,d.plain                  FROM docs_fts f JOIN docs d ON d.id=f.rowid                  WHERE d.trash=0 AND docs_fts MATCH ?1 ORDER BY d.updated DESC LIMIT 200",
            ) {
                if let Ok(rows) = stmt.query_map([&fts_query], summary) {
                    let found: Vec<Value> = rows.filter_map(|row| row.ok()).collect();
                    if !found.is_empty() {
                        return Ok(Value::Array(found));
                    }
                }
            }
            let pattern = format!("%{}%", query.replace('%', "\\%").replace('_', "\\_"));
            let mut stmt = db.prepare(
                "SELECT id,title,preview,updated,created,starred,trash,rev,folder,tags,author,description,plain \
                 FROM docs WHERE trash=0 AND (lower(title) LIKE ?1 ESCAPE '\\' \
                 OR lower(plain) LIKE ?1 ESCAPE '\\' OR lower(tags) LIKE ?1 ESCAPE '\\' \
                 OR lower(folder) LIKE ?1 ESCAPE '\\') ORDER BY updated DESC LIMIT 200",
            )?;
            return Ok(Value::Array(
                stmt.query_map([pattern], summary)?
                    .collect::<rusqlite::Result<Vec<_>>>()?,
            ));
        }
        if let Some(id) = path.strip_prefix("/api/history/") {
            let mut stmt = db.prepare(
                "SELECT rev,title,html,updated FROM history WHERE id=? ORDER BY rev DESC",
            )?;
            let rows = stmt.query_map([id.parse::<i64>()?], |row| {
                Ok(json!({
                    "rev":row.get::<_,i64>(0)?,"title":row.get::<_,String>(1)?,
                    "html":row.get::<_,String>(2)?,"updated":row.get::<_,String>(3)?
                }))
            })?;
            return Ok(Value::Array(rows.collect::<rusqlite::Result<Vec<_>>>()?));
        }
        if let Some(id) = path.strip_prefix("/api/docs/") {
            return one(db, id.parse()?);
        }
        bail!("Ruta de documentos desconocida")
    }

    let b = body.unwrap();
    match path {
        "/api/doc-templates" => {
            if b["delete"] == true {
                db.execute(
                    "DELETE FROM doc_templates WHERE id=?",
                    [b["id"].as_i64().unwrap_or_default()],
                )?;
            } else {
                let name = clean(&b["name"], 200);
                ensure!(!name.is_empty(), "La plantilla necesita un nombre");
                let html = b["html"].as_str().unwrap_or_default();
                ensure!(html.len() <= 16_000_000, "La plantilla supera los 16 MB");
                let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, false);
                if let Some(id) = b["id"].as_i64().filter(|id| *id != 0) {
                    db.execute(
                        "UPDATE doc_templates SET name=?,description=?,html=?,updated=? WHERE id=?",
                        params![name, clean(&b["description"], 500), html, now, id],
                    )?;
                } else {
                    db.execute(
                        "INSERT INTO doc_templates(name,description,html,updated) VALUES(?,?,?,?)",
                        params![name, clean(&b["description"], 500), html, now],
                    )?;
                }
            }
            return templates(db);
        }
        "/api/personal-dict" => {
            let word = clean(&b["word"], 100).to_lowercase();
            ensure!(
                word.chars().count() >= 2
                    && word.chars().all(|c| c.is_alphabetic() || c == '\'' || c == '-'),
                "Palabra no válida"
            );
            if b["delete"] == true {
                db.execute("DELETE FROM personal_dictionary WHERE word=?", [&word])?;
            } else {
                db.execute(
                    "INSERT OR IGNORE INTO personal_dictionary(word,created) VALUES(?,?)",
                    params![
                        word,
                        Utc::now().to_rfc3339_opts(SecondsFormat::Millis, false)
                    ],
                )?;
            }
            return dictionary(db);
        }
        "/api/docs-duplicate" => {
            let source = one(db, b["id"].as_i64().unwrap_or_default())?;
            let title = format!("Copia de {}", source["title"].as_str().unwrap_or_default());
            return handle(
                db,
                "/api/docs",
                Some(&json!({
                    "title":title,"html":source["html"],"folder":source["folder"],
                    "tags":source["tags"],"author":source["author"],
                    "description":source["description"]
                })),
            );
        }
        "/api/docs" => {}
        _ => bail!("Ruta incorrecta"),
    }

    let id = b["id"].as_i64().filter(|id| *id != 0);
    let old = if let Some(id) = id {
        one(db, id)?
    } else {
        Value::Null
    };
    let field = |key: &str| b.get(key).unwrap_or(&old[key]);
    let title = clean(field("title"), 300);
    let title = if title.is_empty() {
        "Documento sin título".to_owned()
    } else {
        title
    };
    let html = field("html").as_str().unwrap_or_default();
    ensure!(html.len() <= 16_000_000, "El documento supera los 16 MB");
    if id.is_some() && (b.get("html").is_some() || b.get("title").is_some()) {
        ensure!(
            b["rev"] == old["rev"],
            "Conflicto de versión. Copia el texto antes de recargar."
        );
    }
    let folder = clean(field("folder"), 200);
    let tags = clean(field("tags"), 500)
        .split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    let author = clean(field("author"), 200);
    let description = clean(field("description"), 1000);
    let changed = old["title"] != title || old["html"] != html;
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, false);
    let time = if changed || id.is_none() {
        now.as_str()
    } else {
        old["updated"].as_str().unwrap_or(&now)
    };
    let created = old["created"].as_str().filter(|value| !value.is_empty()).unwrap_or(time);
    let plain = plain_text(html);
    let preview: String = plain.chars().take(500).collect();
    let flag = |name: &str| field(name) == true || field(name) == 1;
    let key = if let Some(id) = id {
        if changed {
            db.execute(
                "INSERT OR REPLACE INTO history SELECT id,rev,title,html,updated FROM docs WHERE id=?",
                [id],
            )?;
            db.execute(
                "DELETE FROM history WHERE id=?1 AND rev<=(SELECT rev-50 FROM docs WHERE id=?1)",
                [id],
            )?;
        }
        if b["permanent_delete"] == true {
            ensure!(old["trash"] == true, "Solo se borra para siempre desde la papelera");
            db.execute("DELETE FROM history WHERE id=?", [id])?;
            db.execute("DELETE FROM docs WHERE id=?", [id])?;
            return Ok(json!({"deleted":id}));
        }
        db.execute(
            "UPDATE docs SET title=?,html=?,preview=?,plain=?,updated=?,created=?,starred=?,trash=?,folder=?,tags=?,author=?,description=?,rev=rev+? WHERE id=?",
            params![
                title, html, preview, plain, time, created, flag("starred"), flag("trash"),
                folder, tags, author, description, changed, id
            ],
        )?;
        id
    } else {
        db.execute(
            "INSERT INTO docs(title,html,preview,plain,updated,created,starred,trash,folder,tags,author,description) \
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                title, html, preview, plain, time, created, flag("starred"), flag("trash"),
                folder, tags, author, description
            ],
        )?;
        db.last_insert_rowid()
    };
    let _ = db.execute(
        "INSERT INTO docs_fts(docs_fts,rowid,title,plain) VALUES('delete',?,?,?)",
        params![key, old["title"].as_str().unwrap_or_default(), old["plain"].as_str().unwrap_or_default()],
    );
    let _ = db.execute(
        "INSERT INTO docs_fts(rowid,title,plain) VALUES(?,?,?)",
        params![key, title, plain],
    );
    one(db, key)
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert_eq!(h.as_array().unwrap().len(), 25);
        assert_eq!(h[0]["html"], "24");
        assert_eq!(save(json!({"id":1,"trash":true}))?["html"], "25");
        Ok(())
    }
    #[test]
    fn biblioteca_propiedades_y_diccionario() -> Result<()> {
        let db = Connection::open_in_memory()?;
        init(&db)?;
        let doc = handle(
            &db,
            "/api/docs",
            Some(&json!({"title":"Apuntes","html":"<p>Contenido buscable</p>",
                         "folder":"Clase","tags":"historia, examen","author":"Hugo"})),
        )?;
        assert_eq!(doc["folder"], "Clase");
        assert_eq!(doc["words"], 2);
        let found = handle(&db, "/api/docs-search/buscable", None)?;
        assert_eq!(found.as_array().unwrap().len(), 1);
        let copy = handle(&db, "/api/docs-duplicate", Some(&json!({"id":doc["id"]})))?;
        assert!(copy["title"].as_str().unwrap().starts_with("Copia de"));
        handle(
            &db,
            "/api/personal-dict",
            Some(&json!({"word":"Brisa"})),
        )?;
        assert_eq!(handle(&db, "/api/personal-dict", None)?[0], "brisa");
        Ok(())
    }
}
