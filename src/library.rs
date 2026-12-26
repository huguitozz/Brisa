use crate::look;
// Galería, archivos, versiones y autoguardado del editor nativo.
use crate::{api, canvas::Editor};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use eframe::egui::{self, Color32, RichText, Ui, pos2, vec2};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const BLUE: Color32 = Color32::from_rgb(36, 92, 229);
/// Plantillas de documento: nombre, descripción para la tarjeta y contenido.
/// Solo usan elementos que el editor sabe guardar y exportar (encabezados,
/// listas, tablas y tareas marcables).
const TEMPLATES: [(&str, &str, &str); 4] = [
    ("En blanco", "Documento vacío", ""),
    (
        "Apuntes",
        "Clase, conceptos, dudas y repaso",
        concat!(
            "<h1>Apuntes de clase</h1>",
            "<table><tr><td>Asignatura</td><td>Tema</td><td>Fecha</td></tr>",
            "<tr><td></td><td></td><td></td></tr></table>",
            "<h2>Objetivos de la sesión</h2>",
            "<p data-task=\"0\">☐ Entender la idea principal del tema</p>",
            "<p data-task=\"0\">☐ Saber resolver un ejercicio de ejemplo</p>",
            "<p data-task=\"0\">☐ Apuntar las dudas para preguntar</p>",
            "<h2>Ideas principales</h2>",
            "<p>1. Primer concepto: qué es y por qué importa.</p>",
            "<p>2. Segundo concepto: cómo se relaciona con el anterior.</p>",
            "<p>3. Tercer concepto: ejemplo que lo aclara.</p>",
            "<h2>Desarrollo</h2>",
            "<h3>Parte 1</h3><p>Explicación con tus palabras. Si no puedes explicarlo sencillo, aún no lo entiendes.</p>",
            "<h3>Parte 2</h3><p>Procedimiento paso a paso, fórmulas o reglas que haya que aplicar.</p>",
            "<h3>Ejemplo resuelto</h3><p>Enunciado, resolución y qué había que fijarse para no fallar.</p>",
            "<h2>Conceptos clave</h2>",
            "<table><tr><td>Concepto</td><td>Definición</td><td>Ejemplo</td></tr>",
            "<tr><td></td><td></td><td></td></tr>",
            "<tr><td></td><td></td><td></td></tr>",
            "<tr><td></td><td></td><td></td></tr></table>",
            "<h2>Dudas</h2>",
            "<p data-task=\"0\">☐ ¿Qué me queda por entender?</p>",
            "<p data-task=\"0\">☐ ¿Qué entra seguro en el examen?</p>",
            "<h2>Resumen en cinco líneas</h2>",
            "<p>Escribe aquí lo esencial sin mirar los apuntes. Después compáralo y corrige lo que falte.</p>",
            "<h2>Para repasar</h2>",
            "<p>1. Pregunta de repaso sobre la idea principal.</p>",
            "<p>2. Pregunta de repaso sobre el procedimiento.</p>",
            "<p>3. Ejercicio parecido al de clase, hecho sin ayuda.</p>"
        ),
    ),
    (
        "Proyecto",
        "Objetivo, plan, riesgos y seguimiento",
        concat!(
            "<h1>Plan de proyecto</h1>",
            "<table><tr><td>Autor o equipo</td><td>Fecha de inicio</td><td>Entrega</td><td>Estado</td></tr>",
            "<tr><td></td><td></td><td></td><td>En preparación</td></tr></table>",
            "<h2>Objetivo</h2>",
            "<p>Qué resultado quieres conseguir, para quién y cómo sabrás que está conseguido.</p>",
            "<h2>Alcance</h2>",
            "<h3>Incluye</h3><p>• Lo que sí forma parte del proyecto.</p><p>• Otra cosa que sí entra.</p>",
            "<h3>No incluye</h3><p>• Lo que queda fuera, para no dispersarse.</p>",
            "<h2>Plan de trabajo</h2>",
            "<table><tr><td>Fase</td><td>Tarea</td><td>Responsable</td><td>Fecha</td><td>Estado</td></tr>",
            "<tr><td>1. Investigación</td><td>Buscar referencias y decidir el enfoque</td><td></td><td></td><td>Pendiente</td></tr>",
            "<tr><td>2. Desarrollo</td><td>Construir la primera versión completa</td><td></td><td></td><td>Pendiente</td></tr>",
            "<tr><td>3. Revisión</td><td>Probar, corregir y pulir</td><td></td><td></td><td>Pendiente</td></tr>",
            "<tr><td>4. Entrega</td><td>Preparar la versión final y presentarla</td><td></td><td></td><td>Pendiente</td></tr></table>",
            "<h2>Hitos</h2>",
            "<p data-task=\"0\">☐ Enfoque decidido y materiales reunidos</p>",
            "<p data-task=\"0\">☐ Primera versión completa funcionando</p>",
            "<p data-task=\"0\">☐ Revisión hecha con la lista de criterios</p>",
            "<p data-task=\"0\">☐ Entrega preparada y copia guardada</p>",
            "<h2>Riesgos y plan B</h2>",
            "<table><tr><td>Riesgo</td><td>Impacto</td><td>Cómo lo evito o lo resuelvo</td></tr>",
            "<tr><td>Quedarme sin tiempo</td><td>Alto</td><td>Versión mínima lista antes de añadir extras</td></tr>",
            "<tr><td></td><td></td><td></td></tr></table>",
            "<h2>Recursos</h2>",
            "<p>• Materiales, programas y enlaces que vas a usar.</p>",
            "<p>• Personas a las que puedes pedir ayuda.</p>",
            "<h2>Criterios de éxito</h2>",
            "<p data-task=\"0\">☐ Cumple el objetivo descrito arriba</p>",
            "<p data-task=\"0\">☐ Se entiende sin que yo lo explique</p>",
            "<p data-task=\"0\">☐ Está entregado en fecha y formato pedidos</p>",
            "<h2>Próximos pasos</h2>",
            "<p>1. La siguiente acción concreta, hoy mismo.</p>",
            "<p>2. La que viene después.</p>"
        ),
    ),
    (
        "Reunión",
        "Orden del día, acuerdos y tareas",
        concat!(
            "<h1>Acta de reunión</h1>",
            "<table><tr><td>Fecha</td><td>Hora</td><td>Lugar o enlace</td><td>Convoca</td></tr>",
            "<tr><td></td><td></td><td></td><td></td></tr></table>",
            "<h2>Participantes</h2>",
            "<table><tr><td>Nombre</td><td>Rol</td><td>Asiste</td></tr>",
            "<tr><td></td><td></td><td>Sí</td></tr>",
            "<tr><td></td><td></td><td>Sí</td></tr>",
            "<tr><td></td><td></td><td></td></tr></table>",
            "<h2>Objetivo de la reunión</h2>",
            "<p>Qué hay que decidir o dejar claro al salir. Si no hay objetivo, quizá baste un mensaje.</p>",
            "<h2>Orden del día</h2>",
            "<p>1. Primer punto, con su tiempo estimado.</p>",
            "<p>2. Segundo punto.</p>",
            "<p>3. Ruegos y preguntas.</p>",
            "<h2>Temas tratados</h2>",
            "<h3>Punto 1</h3><p>Lo que se ha dicho, las opciones valoradas y lo que queda pendiente de saber.</p>",
            "<h3>Punto 2</h3><p>Resumen breve, sin copiar la conversación entera.</p>",
            "<h2>Acuerdos</h2>",
            "<table><tr><td>Acuerdo</td><td>Responsable</td><td>Fecha límite</td><td>Estado</td></tr>",
            "<tr><td></td><td></td><td></td><td>Pendiente</td></tr>",
            "<tr><td></td><td></td><td></td><td>Pendiente</td></tr></table>",
            "<h2>Tareas</h2>",
            "<p data-task=\"0\">☐ Primera tarea, con responsable y fecha</p>",
            "<p data-task=\"0\">☐ Enviar el acta a los participantes</p>",
            "<h2>Próxima reunión</h2>",
            "<p>Fecha, hora y qué hay que traer preparado.</p>"
        ),
    ),
];

#[derive(Default)]
pub struct Library {
    list: Option<Vec<Value>>,
    templates: Option<Vec<Value>>,
    filter: usize,
    folder_filter: String,
    tag_filter: String,
    sort: usize,
    selected: HashSet<i64>,
    search_cache: Option<(String, Vec<Value>)>,
    properties: Option<Properties>,
    refreshed: Option<std::time::Instant>,
    confirm_delete: Option<i64>,
    open: Option<Open>,
}

struct Properties {
    id: i64,
    rev: i64,
    title: String,
    folder: String,
    tags: String,
    author: String,
    description: String,
    created: String,
    updated: String,
    words: i64,
    starred: bool,
    trash: bool,
}
impl Properties {
    fn from_value(v: &Value) -> Self {
        Self {
            id: v["id"].as_i64().unwrap_or_default(),
            rev: v["rev"].as_i64().unwrap_or_default(),
            title: field(v, "title").into(),
            folder: field(v, "folder").into(),
            tags: field(v, "tags").into(),
            author: field(v, "author").into(),
            description: field(v, "description").into(),
            created: field(v, "created").into(),
            updated: field(v, "updated").into(),
            words: v["words"].as_i64().unwrap_or_default(),
            starred: v["starred"] == true,
            trash: v["trash"] == true,
        }
    }
}
fn complex_html(s: &str) -> bool {
    !s.starts_with(crate::canvas::MARKER)
        && regex::Regex::new(r"(?i)<(?:img|table|a|video|svg|iframe)\b")
            .unwrap()
            .is_match(s)
}
struct Open {
    protect: bool,
    id: i64,
    rev: i64,
    title: String,
    editor: Editor,
    dirty: bool,
    due: Option<Instant>,
    history: Option<Vec<Value>>,
    compare: Option<usize>,
    template_form: Option<(String, String)>,
}
fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn timestamp(v: &Value) -> String {
    chrono::DateTime::parse_from_rfc3339(field(v, "updated"))
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%d/%m/%Y · %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}
fn panel() -> egui::Frame {
    look::glass(true).inner_margin(12)
}
fn primary(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(Color32::WHITE).strong())
        .fill(BLUE)
        .corner_radius(16)
        .min_size(vec2(96., 32.))
}
fn get_array(db: &Connection, path: &str) -> Result<Vec<Value>> {
    match api(db, path, None)? {
        Value::Array(values) => Ok(values),
        _ => anyhow::bail!("No se pudo leer la lista de documentos"),
    }
}
fn file_title(name: &str) -> String {
    let safe: String = name
        .chars()
        .take(50)
        .map(|c| {
            if c.is_alphanumeric() || " ._-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = safe.trim_matches([' ', '.']);
    if safe.is_empty() {
        "Documento".into()
    } else {
        safe.into()
    }
}
fn export_bytes(db: &Connection, title: &str, editor: &Editor, ext: &str) -> Result<Vec<u8>> {
    Ok(match ext {
        "pdf" => crate::pdf::rich(&editor.safe_html())?,
        "docx" => {
            let out = api(db, "/api/docx", Some(json!({"html":editor.html()})))?;
            B64.decode(out["data"].as_str().context("Conversión DOCX fallida")?)?
        }
        "odt" => crate::convert::odt_export(&editor.safe_html(), title)?,
        "md" => crate::convert::markdown_export(&editor.safe_html(), title).into_bytes(),
        "html" => format!(r#"<!doctype html><html lang="es"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>{}</title><style>table{{border-collapse:collapse;width:100%}}td{{border:1px solid #bac7de;padding:8px}}tr:first-child{{background:#edf3ff}}img{{max-width:100%;height:auto}}body{{margin:5% auto;padding:1rem;max-width:740px;font:16px/1.5 Arial;color:#19253d;overflow-wrap:anywhere}}</style><body>{}</body></html>"#, html_escape::encode_text(title), editor.safe_html()).into_bytes(),
        _ => editor.text().as_bytes().to_vec(),
    })
}
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("Carpeta no válida")?)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

impl Open {
    fn new(doc: Value) -> Result<Self> {
        let mut editor = Editor::new(field(&doc, "html"));
        editor.set_document_title(field(&doc, "title"));
        Ok(Self {
            id: doc["id"].as_i64().context("Documento incorrecto")?,
            rev: doc["rev"].as_i64().context("Falta la versión")?,
            title: field(&doc, "title").into(),
            editor,
            protect: complex_html(field(&doc, "html")),
            dirty: false,
            due: None,
            history: None,
            compare: None,
            template_form: None,
        })
    }
    fn load_personal(&mut self, db: &Connection) {
        if let Ok(words) = get_array(db, "/api/personal-dict") {
            self.editor.set_personal_dictionary(
                words
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect::<BTreeSet<_>>(),
            );
        }
    }
    fn save(&mut self, db: &Connection) -> Result<()> {
        if self.dirty {
            self.due = None;
            if self.protect {
                let name = format!("Copia editable de {}", self.title);
                let copy = api(
                    db,
                    "/api/docs",
                    Some(json!({"title":name,"html":self.editor.safe_html()})),
                )?;
                self.id = copy["id"].as_i64().context("Falta ID")?;
                self.rev = copy["rev"].as_i64().context("Falta versión")?;
                self.title = field(&copy, "title").into();
                self.protect = false;
                self.dirty = false;
                self.history = None;
                return Ok(());
            }
            let saved = api(
                db,
                "/api/docs",
                Some(
                    json!({"id":self.id,"rev":self.rev,"html":self.editor.html(),"title":self.title}),
                ),
            )?;
            self.rev = saved["rev"].as_i64().context("Falta la versión guardada")?;
            self.title = field(&saved, "title").into();
            self.dirty = false;
        }
        Ok(())
    }
    fn export(&mut self, db: &Connection, ext: &str, notice: &mut String) -> Result<()> {
        let name = format!("{}.{}", file_title(&self.title), ext);
        let Some(mut path) = rfd::FileDialog::new()
            .set_title("Exportar documento")
            .add_filter(ext, &[ext])
            .set_file_name(name)
            .save_file()
        else {
            return Ok(());
        };
        if path.extension().is_none() {
            path.set_extension(ext);
            ensure!(
                !path.exists(),
                "El archivo ya existe. Escribe su nombre con la extensión para sustituirlo."
            );
        }
        ensure!(
            path.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(ext)),
            "El destino debe tener la extensión .{ext}."
        );
        let bytes = export_bytes(db, &self.title, &self.editor, ext)?;
        write_atomic(&path, &bytes)?;
        *notice = format!("Exportado a {}", path.display());
        Ok(())
    }
    fn page(&mut self, ui: &mut Ui, db: &Connection, notice: &mut String) -> Result<bool> {
        let mut back = false;
        let mut versions = false;
        let mut export = None;
        let mut save_template = false;
        let mut changed = false;
        panel().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                back = ui.button("Volver").clicked();
                let width = (ui.available_width() - 350.).clamp(150., 470.);
                changed = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.title)
                            .desired_width(width)
                            .char_limit(300)
                            .hint_text("Documento sin título")
                            .font(egui::TextStyle::Heading),
                    )
                    .changed();
                ui.label(
                    RichText::new(if self.dirty {
                        "Autoguardando…"
                    } else {
                        "Guardado automáticamente"
                    })
                    .small()
                    .color(look::muted()),
                );
                versions = ui.button("Historial").clicked();
                if ui.button("Guardar como plantilla").clicked() {
                    save_template = true;
                }
                ui.menu_button("Exportar", |ui| {
                    for (ext, label) in [
                        ("docx", "Word (.docx)"),
                        ("odt", "LibreOffice (.odt)"),
                        ("pdf", "PDF (.pdf)"),
                        ("md", "Markdown (.md)"),
                        ("html", "Página web (.html)"),
                        ("txt", "Texto plano (.txt)"),
                    ] {
                        if ui.button(label).clicked() {
                            export = Some(ext);
                            ui.close_menu();
                        }
                    }
                });
            });
        });
        ui.add_space(6.);
        if self.protect {
            ui.label("Este documento contiene elementos que el editor simplifica. Al modificarlo se guardará una copia editable y se conservará el original.");
        }
        self.editor.set_document_title(&self.title.clone());
        changed |= self.editor.show(ui);
        if let Some(word) = self.editor.pending_personal_word.take() {
            let _ = api(db, "/api/personal-dict", Some(json!({"word":word})));
        }
        if save_template {
            self.template_form = Some((self.title.clone(), String::new()));
        }
        if let Some((name, description)) = &mut self.template_form {
            let mut active = true;
            let mut confirmed = false;
            egui::Window::new("Guardar como plantilla")
                .open(&mut active)
                .collapsible(false)
                .show(ui.ctx(), |ui| {
                    ui.label("Nombre");
                    ui.add(egui::TextEdit::singleline(name).desired_width(320.));
                    ui.label("Descripción");
                    ui.add(egui::TextEdit::singleline(description).desired_width(320.));
                    if ui.add(primary("Guardar plantilla")).clicked() {
                        confirmed = true;
                    }
                });
            if confirmed {
                let (name, description) = self.template_form.take().unwrap();
                api(
                    db,
                    "/api/doc-templates",
                    Some(json!({"name":name,"description":description,"html":self.editor.html()})),
                )?;
                *notice = "Plantilla guardada".into();
            } else if !active {
                self.template_form = None;
            }
        }
        if changed {
            self.dirty = true;
            self.due = Some(Instant::now() + Duration::from_millis(650));
        }
        if let Some(ext) = export {
            self.export(db, ext, notice)?;
        }
        if let Some(due) = self.due {
            let delay = due.saturating_duration_since(Instant::now());
            if delay.is_zero() {
                self.save(db)?;
            } else {
                ui.ctx().request_repaint_after(delay);
            }
        }
        if versions || back {
            self.save(db)?;
        }
        if back {
            return Ok(true);
        }
        if versions {
            self.history = Some(get_array(db, &format!("/api/history/{}", self.id))?);
        }
        if let Some(history) = &self.history {
            let mut active = true;
            let mut restored = None;
            let mut compare = None;
            egui::Window::new("Historial de versiones")
                .open(&mut active)
                .default_width(430.)
                .resizable(true)
                .show(ui.ctx(), |ui| {
                    if history.is_empty() {
                        ui.label("Aún no hay versiones anteriores.");
                    } else {
                        ui.label("Al restaurar se conserva la versión actual en el historial.");
                    }
                    egui::ScrollArea::vertical()
                        .max_height(380.)
                        .show(ui, |ui| {
                            for (i, v) in history.iter().enumerate() {
                                ui.separator();
                                ui.label(
                                    RichText::new(format!(
                                        "Versión {} · {}",
                                        v["rev"],
                                        timestamp(v)
                                    ))
                                    .strong(),
                                );
                                ui.horizontal(|ui| {
                                    if ui.button("Restaurar").clicked() {
                                        restored = Some(i);
                                    }
                                    if ui.button("Comparar").clicked() {
                                        compare = Some(i);
                                    }
                                    ui.add(egui::Label::new(field(v, "title")).truncate());
                                });
                            }
                        });
                });
            if let Some(i) = compare {
                self.compare = Some(i);
            }
            if let Some(i) = self.compare {
                if let Some(version) = self.history.as_ref().and_then(|h| h.get(i)) {
                    let old_text = Editor::new(field(version, "html")).text();
                    let new_text = self.editor.text();
                    let old_lines: Vec<&str> = old_text.lines().collect();
                    let new_lines: Vec<&str> = new_text.lines().collect();
                    let mut open = true;
                    egui::Window::new("Comparación de versiones")
                        .open(&mut open)
                        .default_width(640.)
                        .resizable(true)
                        .show(ui.ctx(), |ui| {
                            ui.label("Verde: añadido desde esa versión · Rojo: eliminado");
                            egui::ScrollArea::vertical().max_height(460.).show(ui, |ui| {
                                for line in &new_lines {
                                    if !old_lines.contains(line) {
                                        ui.colored_label(
                                            Color32::from_rgb(20, 130, 70),
                                            format!("+ {line}"),
                                        );
                                    }
                                }
                                for line in &old_lines {
                                    if !new_lines.contains(line) {
                                        ui.colored_label(
                                            Color32::from_rgb(195, 64, 48),
                                            format!("− {line}"),
                                        );
                                    }
                                }
                                if old_lines == new_lines {
                                    ui.label("Sin diferencias de texto.");
                                }
                            });
                        });
                    if !open {
                        self.compare = None;
                    }
                } else {
                    self.compare = None;
                }
            }
            if let Some(i) = restored {
                self.save(db)?;
                let (title, html) = {
                    let v = &self.history.as_ref().unwrap()[i];
                    (field(v, "title").to_owned(), field(v, "html").to_owned())
                };
                self.title = title;
                self.editor = Editor::new(&html);
                self.editor.set_document_title(&self.title.clone());
                self.load_personal(db);
                self.protect = complex_html(&html);
                self.dirty = true;
                self.history = None;
                self.save(db)?;
                *notice = "Versión restaurada".into();
            } else if !active {
                self.history = None;
            }
        }
        Ok(false)
    }
}

enum Action {
    New(usize),
    NewCustom(i64),
    DeleteTemplate(i64),
    Import,
    Read(i64),
    Duplicate(i64),
    Patch(Value),
    Properties(i64),
    Toggle(i64),
    ExportSelected(&'static str),
    PermanentDelete(i64),

}
impl Library {
    pub fn flush(&mut self, db: &Connection) -> Result<()> {
        if let Some(open) = &mut self.open {
            open.save(db)?;
        }
        self.list = None;
        Ok(())
    }
    fn create(&mut self, db: &Connection, name: &str, html: &str) -> Result<()> {
        let doc = api(
            db,
            "/api/docs",
            Some(json!({"title":name,"html":html,"folder":self.folder_filter,"tags":self.tag_filter})),
        )?;
        let mut open = Open::new(doc)?;
        open.load_personal(db);
        self.open = Some(open);
        self.list = None;
        Ok(())
    }
    fn export_selected(&mut self, db: &Connection, ext: &str, notice: &mut String) -> Result<()> {
        let Some(folder) = rfd::FileDialog::new()
            .set_title("Carpeta para exportar")
            .pick_folder()
        else {
            return Ok(());
        };
        let mut used: HashSet<PathBuf> = HashSet::new();
        let mut count = 0usize;
        for id in self.selected.iter().copied().collect::<Vec<_>>() {
            let doc = api(db, &format!("/api/docs/{id}"), None)?;
            let title = field(&doc, "title").to_owned();
            let editor = Editor::new(field(&doc, "html"));
            let bytes = export_bytes(db, &title, &editor, ext)?;
            let mut path = folder.join(format!("{}.{}", file_title(&title), ext));
            let mut suffix = 2;
            while path.exists() || used.contains(&path) {
                path = folder.join(format!("{} ({suffix}).{}", file_title(&title), ext));
                suffix += 1;
            }
            write_atomic(&path, &bytes)?;
            used.insert(path);
            count += 1;
        }
        *notice = format!("Exportados {count} documentos a {}", folder.display());
        Ok(())
    }
    fn import(&mut self, db: &Connection) -> Result<()> {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Importar documento")
            .add_filter("Documentos", &["txt", "html", "htm", "docx", "odt", "md", "markdown"])
            .pick_file()
        else {
            return Ok(());
        };
        ensure!(
            fs::metadata(&path)?.len() <= 10 * 1024 * 1024,
            "El archivo supera los 10 MB"
        );
        let name = path
            .file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or("Importado");
        let ext = path
            .extension()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let html = match ext.as_str() {
            "docx" => {
                let data = B64.encode(fs::read(&path)?);
                let out = api(db, "/api/docx", Some(json!({"data":data})))?;
                Editor::new(out["html"].as_str().context("Conversión DOCX fallida")?).html()
            }
            "odt" => Editor::new(&crate::convert::odt_import(&fs::read(&path)?)?).html(),
            "md" | "markdown" => {
                Editor::new(&crate::convert::markdown_import(&fs::read_to_string(&path)?)).html()
            }
            "html" | "htm" => Editor::new(&fs::read_to_string(&path)?).safe_html(),
            "txt" => fs::read_to_string(&path)?
                .split('\n')
                .map(|s| {
                    format!(
                        "<p>{}</p>",
                        html_escape::encode_text(s.trim_end_matches('\r'))
                    )
                })
                .collect(),
            _ => anyhow::bail!("Selecciona un documento DOCX, ODT, Markdown, HTML o TXT."),
        };
        self.create(db, name, &html)
    }
    fn gallery(&mut self, ui: &mut Ui, db: &Connection, search: &str, notice: &mut String) -> Result<()> {
        if self.list.is_none() {
            self.list = Some(get_array(db, "/api/docs")?);
        }
        if self.templates.is_none() {
            self.templates = Some(get_array(db, "/api/doc-templates").unwrap_or_default());
        }
        let mut action = None;
        let query = search.trim().to_lowercase();
        if !query.is_empty()
            && self
                .search_cache
                .as_ref()
                .is_none_or(|(cached, _)| cached != &query)
        {
            let encoded = query.replace('%', "%25").replace(' ', "%20");
            let results = get_array(db, &format!("/api/docs-search/{encoded}"))
                .unwrap_or_default();
            self.search_cache = Some((query.clone(), results));
        }
        let folders: Vec<String> = self
            .list
            .iter()
            .flatten()
            .map(|item| field(item, "folder").to_owned())
            .filter(|folder| !folder.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let tags: Vec<String> = self
            .list
            .iter()
            .flatten()
            .flat_map(|item| {
                field(item, "tags")
                    .split(',')
                    .map(|tag| tag.trim().to_owned())
                    .collect::<Vec<_>>()
            })
            .filter(|tag| !tag.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let custom_templates = self.templates.as_deref().unwrap_or_default();
        let all = self.list.as_deref().unwrap_or_default();
        let counts = [
            all.iter().filter(|v| v["trash"] != true).count(),
            all.iter().filter(|v| v["trash"] != true && v["starred"] == true).count(),
            all.iter().filter(|v| v["trash"] == true).count(),
        ];
        egui::ScrollArea::vertical()
            .id_salt("doc_gallery")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                let margin = ((ui.available_width() - 1020.) * 0.5).max(10.);
                ui.horizontal_top(|ui| {
                    ui.add_space(margin);
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - margin).max(200.));
                        ui.add_space(20.);
                        ui.horizontal_wrapped(|ui| {
                            ui.heading("Crear un documento");
                            ui.add_space(12.);
                            if ui
                                .add(primary("Importar"))
                                .on_hover_text("DOCX, ODT, Markdown, HTML o TXT")
                                .clicked()
                            {
                                action = Some(Action::Import);
                            }
                        });
                        ui.add_space(12.);
                        let cols = if ui.available_width() < 680. { 2 } else { 4 };
                        let w = (ui.available_width() + ui.spacing().item_spacing.x) / cols as f32
                            - ui.spacing().item_spacing.x
                            - 1.;
                        for row in 0..4 / cols {
                            ui.horizontal(|ui| {
                                for i in row * cols..(row + 1) * cols {
                                    if card(ui, i, w) {
                                        action = Some(Action::New(i));
                                    }
                                }
                            });
                        }
                        if !custom_templates.is_empty() {
                            ui.add_space(14.);
                            ui.label(RichText::new("Tus plantillas").strong());
                            ui.horizontal_wrapped(|ui| {
                                for template in custom_templates {
                                    let Some(id) = template["id"].as_i64() else {
                                        continue;
                                    };
                                    let label = if field(template, "description").is_empty() {
                                        field(template, "name").to_owned()
                                    } else {
                                        format!(
                                            "{} · {}",
                                            field(template, "name"),
                                            field(template, "description")
                                        )
                                    };
                                    if ui.button(label).clicked() {
                                        action = Some(Action::NewCustom(id));
                                    }
                                    if ui.small_button("Borrar").clicked() {
                                        action = Some(Action::DeleteTemplate(id));
                                    }
                                }
                            });
                        }
                        ui.add_space(20.);
                        ui.horizontal_wrapped(|ui| {
                            for (i, label) in
                                ["Recientes", "Destacados", "Papelera"].iter().enumerate()
                            {
                                let title = RichText::new(format!("{label}  {}", counts[i])).strong();
                                if ui.selectable_value(&mut self.filter, i, title).changed() {
                                    self.selected.clear();
                                    ui.ctx().request_repaint();
                                }
                            }
                            if self.filter == 2 && ui.add_enabled(counts[2] > 0, egui::Button::new("Vaciar papelera")).clicked() {
                                self.confirm_delete=Some(-1);
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Carpeta");
                            egui::ComboBox::from_id_salt("filtro_carpeta")
                                .selected_text(if self.folder_filter.is_empty() {
                                    "Todas"
                                } else {
                                    &self.folder_filter
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut self.folder_filter,
                                        String::new(),
                                        "Todas",
                                    );
                                    for folder in &folders {
                                        ui.selectable_value(
                                            &mut self.folder_filter,
                                            folder.clone(),
                                            folder,
                                        );
                                    }
                                });
                            ui.label("Etiqueta");
                            egui::ComboBox::from_id_salt("filtro_etiqueta")
                                .selected_text(if self.tag_filter.is_empty() {
                                    "Todas"
                                } else {
                                    &self.tag_filter
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut self.tag_filter,
                                        String::new(),
                                        "Todas",
                                    );
                                    for tag in &tags {
                                        ui.selectable_value(
                                            &mut self.tag_filter,
                                            tag.clone(),
                                            tag,
                                        );
                                    }
                                });
                            ui.label("Orden");
                            egui::ComboBox::from_id_salt("filtro_orden")
                                .selected_text(
                                    ["Recientes", "Título", "Más palabras", "Creación"]
                                        [self.sort],
                                )
                                .show_ui(ui, |ui| {
                                    for (i, label) in
                                        ["Recientes", "Título", "Más palabras", "Creación"]
                                            .iter()
                                            .enumerate()
                                    {
                                        ui.selectable_value(&mut self.sort, i, *label);
                                    }
                                });
                        });
                        let source = if !query.is_empty() && self.filter != 2 {
                            self.search_cache.as_ref().map(|(_, v)| v.as_slice()).unwrap_or_default()
                        } else {
                            all
                        };
                        let items = visible_documents(source, self.filter, &self.folder_filter,
                            &self.tag_filter, &query, self.sort);
                        let visible_ids: HashSet<_> = items.iter().map(|(id, _)| *id).collect();
                        self.selected.retain(|id| visible_ids.contains(id));
                        ui.horizontal_wrapped(|ui| {
                            let mut checked = !items.is_empty() && self.selected.len() == items.len();
                            if ui.add_enabled(!items.is_empty(),
                                egui::Checkbox::new(&mut checked, format!("Seleccionar todos ({})", items.len())))
                                .changed()
                            {
                                if checked {
                                    self.selected = visible_ids;
                                } else {
                                    self.selected.clear();
                                }
                            }
                            if !self.folder_filter.is_empty() || !self.tag_filter.is_empty() {
                                if ui.button("Quitar filtros").clicked() {
                                    self.folder_filter.clear();
                                    self.tag_filter.clear();
                                    ui.ctx().request_repaint();
                                }
                            }
                            if !self.selected.is_empty() {
                                ui.label(format!("{} seleccionados", self.selected.len()));
                                ui.menu_button("Exportar seleccionados", |ui| {
                                    for (ext, label) in [
                                        ("pdf", "PDF"),
                                        ("docx", "Word"),
                                        ("odt", "LibreOffice"),
                                        ("md", "Markdown"),
                                        ("html", "HTML"),
                                        ("txt", "Texto"),
                                    ] {
                                        if ui.button(label).clicked() {
                                            action = Some(Action::ExportSelected(ext));
                                            ui.close_menu();
                                        }
                                    }
                                });
                                if ui.button("Limpiar selección").clicked() {
                                    self.selected.clear();
                                }
                            }
                        });
                        ui.add_space(8.);
                        panel().inner_margin(egui::Margin::symmetric(14,3)).show(ui, |ui| {
                            let slot=ui.id().with("doc_tab_fade");
                            let now=ui.input(|i|i.time);
                            let start=ui.data_mut(|d|{
                                let state=d.get_temp_mut_or_insert_with(slot,||(self.filter,now));
                                if state.0!=self.filter { *state=(self.filter,now); }
                                state.1
                            });
                            ui.multiply_opacity(0.65+0.35*crate::motion(ui.ctx(),start,0.14));
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 0.;
                            for (id, item) in items.iter().copied() {
                                if let Some(selected) =
                                    ui.push_id(id, |ui| document_row(ui, item, id, self.selected.contains(&id))).inner
                                {
                                    action = Some(selected);
                                }
                            }
                            if items.is_empty() {
                                ui.add_space(16.);
                                ui.label(if !query.is_empty() || !self.folder_filter.is_empty() || !self.tag_filter.is_empty() {
                                    "No hay coincidencias."
                                } else {
                                    [
                                        "Crea tu primer documento o importa un archivo.",
                                        "Pulsa Destacar para añadir documentos aquí.",
                                        "La papelera está vacía.",
                                    ][self.filter]
                                });
                                ui.add_space(16.);
                            }
                        });
                        ui.add_space(24.);
                    });
                });
            });
        // Propiedades del documento elegido.
        if let Some(properties) = &mut self.properties {
            let mut active = true;
            let mut save = false;
            egui::Window::new("Propiedades")
                .open(&mut active)
                .collapsible(false)
                .default_width(460.)
                .show(ui.ctx(), |ui| {
                    for (label, value) in [
                        ("Título", &mut properties.title),
                        ("Carpeta", &mut properties.folder),
                        ("Etiquetas (separadas por comas)", &mut properties.tags),
                        ("Autor", &mut properties.author),
                    ] {
                        ui.label(label);
                        ui.add(egui::TextEdit::singleline(value).desired_width(420.));
                    }
                    ui.label("Descripción");
                    ui.add(
                        egui::TextEdit::multiline(&mut properties.description)
                            .desired_width(420.)
                            .desired_rows(3),
                    );
                    ui.checkbox(&mut properties.starred, "Destacado");
                    ui.label(
                        RichText::new(format!(
                            "Creado: {} · Actualizado: {} · Revisión {} · {} palabras{}",
                            properties.created,
                            properties.updated,
                            properties.rev,
                            properties.words,
                            if properties.trash { " · En papelera" } else { "" }
                        ))
                        .small()
                        .color(look::muted()),
                    );
                    if ui.add(primary("Guardar propiedades")).clicked() {
                        save = true;
                    }
                });
            if save {
                let properties = self.properties.take().unwrap();
                api(
                    db,
                    "/api/docs",
                    Some(json!({
                        "id":properties.id,"rev":properties.rev,"title":properties.title,
                        "folder":properties.folder,"tags":properties.tags,
                        "author":properties.author,"description":properties.description,
                        "starred":properties.starred
                    })),
                )?;
                self.list = None;
                self.search_cache = None;
                *notice = "Propiedades guardadas".into();
                ui.ctx().request_repaint();
            } else if !active {
                self.properties = None;
            }
        }
        if let Some(id) = self.confirm_delete {
            let mut active = true;
            let mut confirmed = false;
            let mut cancelled = false;
            egui::Window::new("Borrar para siempre")
                .open(&mut active)
                .collapsible(false)
                .show(ui.ctx(), |ui| {
                    ui.label(if id == -1 {"Se borrarán todos los documentos de la papelera y sus historiales, incluso los ocultos por filtros."} else {"Este documento y su historial se borrarán para siempre."});
                    ui.horizontal(|ui| {
                        if ui.button("Borrar para siempre").clicked() {
                            confirmed = true;
                        }
                        if ui.button("Cancelar").clicked() {
                            cancelled = true;
                        }
                    });
                });
            if cancelled {
                active = false;
            }
            if confirmed {
                if id == -1 {
                    let tx=db.unchecked_transaction()?;
                    tx.execute("DELETE FROM history WHERE id IN (SELECT id FROM docs WHERE trash=1)",[])?;
                    tx.execute("DELETE FROM docs WHERE trash=1",[])?;
                    tx.commit()?;
                    self.selected.clear();
                } else {
                    api(db,"/api/docs",Some(json!({"id":id,"permanent_delete":true})))?;
                }
                self.confirm_delete = None;
                self.selected.remove(&id);
                self.list = None;
                self.search_cache = None;
                *notice = if id == -1 {"Papelera vaciada"} else {"Documento borrado para siempre"}.into();
                ui.ctx().request_repaint();
            } else if !active {
                self.confirm_delete = None;
            }
        }
        match action {
            Some(Action::Import) => self.import(db)?,
            Some(Action::New(i)) => {
                let (name, _, html) = TEMPLATES[i];
                // Se guarda ya como documento nativo: si no, la tabla de la
                // plantilla se trataría como HTML complejo y al editarla se
                // crearía una copia en vez de editar este documento.
                let html = Editor::new(html).html();
                self.create(
                    db,
                    if i == 0 {
                        "Documento sin título"
                    } else {
                        name
                    },
                    &html,
                )?;
            }
            Some(Action::NewCustom(id)) => {
                if let Some(template) = self
                    .templates
                    .iter()
                    .flatten()
                    .find(|template| template["id"].as_i64() == Some(id))
                    .cloned()
                {
                    let html = Editor::new(field(&template, "html")).html();
                    self.create(db, field(&template, "name"), &html)?;
                }
            }
            Some(Action::DeleteTemplate(id)) => {
                api(db, "/api/doc-templates", Some(json!({"id":id,"delete":true})))?;
                self.templates = None;
                *notice = "Plantilla borrada".into();
            }
            Some(Action::Read(id)) => {
                let mut open = Open::new(api(db, &format!("/api/docs/{id}"), None)?)?;
                open.load_personal(db);
                self.open = Some(open);
            }
            Some(Action::Duplicate(id)) => {
                api(db, "/api/docs-duplicate", Some(json!({"id":id})))?;
                self.list = None;
                self.search_cache = None;
                *notice = "Documento duplicado".into();
            }
            Some(Action::Patch(data)) => {
                api(db, "/api/docs", Some(data))?;
                self.list = None;
                self.search_cache = None;
            }
            Some(Action::Properties(id)) => {
                let doc = api(db, &format!("/api/docs/{id}"), None)?;
                self.properties = Some(Properties::from_value(&doc));
            }
            Some(Action::Toggle(id)) => {
                if !self.selected.remove(&id) {
                    self.selected.insert(id);
                }
            }
            Some(Action::ExportSelected(ext)) => self.export_selected(db, ext, notice)?,
            Some(Action::PermanentDelete(id)) => self.confirm_delete = Some(id),

            None => return Ok(()),
        }
        ui.ctx().request_repaint();
        Ok(())
    }
    pub fn show(&mut self, ui: &mut Ui, db: &Connection, search: &str, notice: &mut String) {
        crate::transition(ui, (self.open.is_some(),));
        if self.open.is_none() {
            let period=std::time::Duration::from_secs(5);
            ui.ctx().request_repaint_after(period);
            if self.refreshed.is_none_or(|t|t.elapsed()>=period) {
                self.refreshed=Some(std::time::Instant::now());
                self.list=None;
                self.templates=None;
                self.search_cache=None;
            }
        }
        let result = if let Some(open) = &mut self.open {
            match open.page(ui, db, notice) {
                Ok(true) => {
                    self.open = None;
                    self.list = None;
                    self.search_cache = None;
                    ui.ctx().request_repaint();
                    Ok(())
                }
                Ok(false) => Ok(()),
                Err(e) => Err(e),
            }
        } else {
            self.gallery(ui, db, search, notice)
        };
        if let Err(e) = result {
            *notice = format!("Documentos · {e}");
        }
    }
}
// Keep only references to matching documents. A preview or a large template
// should not have to be cloned for each frame of an animation.
fn visible_documents<'a>(
    source: &'a [Value],
    filter: usize,
    folder: &str,
    tag: &str,
    query: &str,
    sort: usize,
) -> Vec<(i64, &'a Value)> {
    let mut items: Vec<_> = source.iter().filter_map(|item| {
        let trashed = item["trash"] == true;
        if trashed != (filter == 2)
            || filter == 1 && item["starred"] != true
            || !folder.is_empty() && field(item, "folder") != folder
            || !tag.is_empty() && !field(item, "tags").split(',').any(|t| t.trim() == tag)
            || trashed && !query.is_empty() && !["title", "preview"].iter()
                .any(|k| field(item, k).to_lowercase().contains(query))
        {
            return None;
        }
        Some((item["id"].as_i64()?, item))
    }).collect();
    match sort {
        1 => items.sort_by_cached_key(|(_, item)| field(item, "title").to_lowercase()),
        2 => items.sort_by_key(|(_, item)| std::cmp::Reverse(item["words"].as_i64().unwrap_or_default())),
        3 => items.sort_by(|(_, a), (_, b)| field(b, "created").cmp(field(a, "created"))),
        _ => {}
    }
    items
}

fn document_row(ui: &mut Ui, item: &Value, id: i64, selected: bool) -> Option<Action> {
    let (r, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 64.), egui::Sense::click());
    if !ui.is_rect_visible(r) {
        return None;
    }
    let p = ui.painter_at(r);
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if selected {
        p.rect_filled(r, 9., look::soft());
    } else if response.hovered() {
        p.rect_filled(r, 9., look::hover());
    }
    p.line_segment(
        [
            r.left_bottom() + vec2(12., -0.5),
            r.right_bottom() - vec2(12., 0.5),
        ],
        (1., look::line()),
    );
    // Register the whole row first. The controls laid over it take priority.
    let mut action = response.clicked().then_some(Action::Read(id));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(r.shrink2(vec2(12., 0.)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let ui = &mut child;
    ui.spacing_mut().item_spacing.y = 4.;
    let roomy = ui.available_width() > 610.;
    let width = (ui.available_width() - if roomy { 434. } else { 264. }).max(40.);
    let preview = field(item, "preview");
    let mut checked = selected;
    if ui.checkbox(&mut checked, "").changed() {
        action = Some(Action::Toggle(id));
    }
    if roomy {
        let (icon, _) = ui.allocate_exact_size(vec2(24., 30.), egui::Sense::hover());
        p.rect_filled(icon, 4., BLUE);
        for (i, len) in [14., 14., 9.].iter().enumerate() {
            let start = icon.min + vec2(5., 9. + i as f32 * 5.);
            p.line_segment([start, start + vec2(*len, 0.)], (1.6, Color32::WHITE));
        }
    }
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.add_space(10.);
        ui.add(
            egui::Label::new(
                RichText::new(field(item, "title"))
                    .strong()
                    .color(look::ink())
                    .size(16.),
            )
            .truncate()
            .selectable(false),
        );
        let meta = [
            field(item, "folder"),
            field(item, "tags"),
        ]
        .iter()
        .filter(|value| !value.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" · ");
        let preview_owned = if preview.is_empty() && !meta.is_empty() {
            meta
        } else if preview.is_empty() {
            "Documento vacío".to_owned()
        } else if meta.is_empty() {
            preview.to_owned()
        } else {
            format!("{meta} — {preview}")
        };
        ui.add(
            egui::Label::new(
                RichText::new(preview_owned)
                .size(13.)
                .color(look::muted()),
            )
            .truncate()
            .selectable(false),
        );
    });
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if item["trash"] == true {
            ui.menu_button("···", |ui| {
                if ui.button("Propiedades").clicked() {
                    action = Some(Action::Properties(id));
                    ui.close_menu();
                }
                if ui.button("Borrar para siempre").clicked() {
                    action = Some(Action::PermanentDelete(id));
                    ui.close_menu();
                }
            });
            if ui.button("Restaurar").clicked() {
                action = Some(Action::Patch(json!({"id":id,"trash":false})));
            }
        } else {
            ui.menu_button("···", |ui| {
                if ui.button("Abrir").clicked() {
                    action = Some(Action::Read(id));
                    ui.close_menu();
                }
                if ui.button("Duplicar").clicked() {
                    action = Some(Action::Duplicate(id));
                    ui.close_menu();
                }
                if ui.button("Propiedades").clicked() {
                    action = Some(Action::Properties(id));
                    ui.close_menu();
                }
            });
            if ui.button("Papelera").on_hover_text("Mover a la papelera").clicked() {
                action = Some(Action::Patch(json!({"id":id,"trash":true})));
            }
            let star = item["starred"] == true;
            if ui
                .selectable_label(star, if star { "Destacado" } else { "Destacar" })
                .clicked()
            {
                action = Some(Action::Patch(json!({"id":id,"starred":!star})));
            }
        }
        if roomy {
            ui.add_space(12.);
            ui.add(
                egui::Label::new(
                    RichText::new(timestamp(item))
                        .size(13.)
                        .color(look::muted()),
                )
                .selectable(false),
            );
        }
    });
    action
}

fn card(ui: &mut Ui, i: usize, w: f32) -> bool {
    let (r, response) = ui.allocate_exact_size(vec2(w, 146.), egui::Sense::click());
    let active = response.hovered() || response.has_focus();
    let hover = ui.ctx().animate_bool_with_time(response.id, active, 0.14);
    let p = ui.painter_at(r);
    p.rect_filled(r, 14., crate::mix(look::line()..=look::accent(), hover));
    p.rect_filled(r.shrink(1.5), 13., look::panel());
    let top = egui::Rect::from_min_max(r.min + vec2(3., 3.), r.max - vec2(3., 49.));
    p.rect_filled(top, 11., crate::mix(look::hover()..=look::soft(), hover));
    let mid = top.center();
    if i == 0 {
        p.circle_filled(mid, 22. + 2. * hover, BLUE);
        for offset in [vec2(10., 0.), vec2(0., 10.)] {
            p.line_segment([mid - offset, mid + offset], (2.5, Color32::WHITE));
        }
    } else {
        let paper = egui::Rect::from_center_size(mid, vec2((w * 0.68).min(118.), 72.));
        p.rect_filled(paper.translate(vec2(0., 2.)), 5., Color32::from_black_alpha(20));
        p.rect_filled(paper, 5., Color32::WHITE);
        let width = paper.width() - 20.;
        let origin = paper.min + vec2(10., 11.);
        let gray = Color32::from_rgb(196, 209, 229);
        let bar = |x, y, w, h, color| {
            let pos = origin + vec2(x, y);
            p.rect_filled(egui::Rect::from_min_size(pos, vec2(w, h)), 1., color);
        };
        bar(0., 0., width * 0.56, 5., BLUE);
        match i {
            1 => {
                for (line, scale) in [1., 0.86, 0.55, 0.96, 0.72].iter().enumerate() {
                    bar(0., 13. + line as f32 * 8., width * scale, 2.5,
                        if line == 2 { BLUE } else { gray });
                }
            }
            2 => {
                for col in 0..3 {
                    let x = col as f32 * width / 3.;
                    bar(x, 14., width / 3. - 2., 7., Color32::from_rgb(148, 183, 252));
                    for row in 0..3 {
                        bar(x, 23. + row as f32 * 9., width / 3. - 2., 7., gray);
                    }
                }
            }
            _ => {
                for row in 0..3 {
                    let y = 14. + row as f32 * 13.;
                    bar(0., y, 7., 7., BLUE);
                    bar(12., y + 2., (width - 12.) * (1. - row as f32 * 0.1), 3., gray);
                }
            }
        }
    }
    p.text(pos2(r.center().x, r.bottom() - 33.), egui::Align2::CENTER_CENTER,
        TEMPLATES[i].0, egui::FontId::proportional(16.), look::ink());
    let short = ["Desde cero", "Clase y repaso", "Plan e hitos", "Acta y tareas"];
    p.text(pos2(r.center().x, r.bottom() - 14.), egui::Align2::CENTER_CENTER,
        if w >= 235. { TEMPLATES[i].1 } else { short[i] },
        egui::FontId::proportional(12.), look::muted());
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("{} · {}", TEMPLATES[i].0, TEMPLATES[i].1))
        .clicked()
}

#[test]
fn plantillas_con_estructura() {
    for (name, description, html) in &TEMPLATES[1..] {
        assert!(!description.is_empty(), "{name}");
        let doc = Editor::new(html);
        let text = doc.text();
        // Cada plantilla trae secciones, una tabla y tareas marcables.
        assert!(text.matches('\n').count() >= 15, "{name}: {text}");
        assert!(html.contains("<table>"), "{name}");
        assert!(html.contains("data-task"), "{name}");
        assert!(doc.html().contains("<table>"), "{name}");
        assert!(doc.safe_html().contains("data-task"), "{name}");
    }
    let apuntes = Editor::new(TEMPLATES[1].2).text();
    for section in ["Objetivos", "Conceptos clave", "Resumen", "Para repasar"] {
        assert!(apuntes.contains(section), "{section}");
    }
    let proyecto = Editor::new(TEMPLATES[2].2).text();
    for section in ["Alcance", "Plan de trabajo", "Riesgos", "Criterios de éxito"] {
        assert!(proyecto.contains(section), "{section}");
    }
    let reunion = Editor::new(TEMPLATES[3].2).text();
    for section in ["Orden del día", "Acuerdos", "Próxima reunión"] {
        assert!(reunion.contains(section), "{section}");
    }
}

#[test]
fn autosave_and_conflict() -> Result<()> {
    let db = Connection::open_in_memory()?;
    crate::docs::init(&db)?;
    let mut lib = Library::default();
    lib.create(&db, "Original", "<p>Texto</p>")?;
    let open = lib.open.as_mut().unwrap();
    open.title = "Revisión".into();
    open.dirty = true;
    lib.flush(&db)?;
    let stored = api(&db, "/api/docs/1", None)?;
    assert_eq!(stored["title"], "Revisión");
    assert_eq!(stored["rev"], 2);
    api(
        &db,
        "/api/docs",
        Some(json!({"id":1,"rev":2,"title":"Modificación externa"})),
    )?;
    let open = lib.open.as_mut().unwrap();
    open.dirty = true;
    open.title = "Modificación local".into();
    assert!(lib.flush(&db).is_err());
    assert!(lib.open.unwrap().dirty);
    assert_eq!(
        api(&db, "/api/docs/1", None)?["title"],
        "Modificación externa"
    );
    Ok(())
}

#[test]
fn preserva_original_complejo() -> Result<()> {
    let db = Connection::open_in_memory()?;
    crate::docs::init(&db)?;
    let mut lib = Library::default();
    let original = "<p>Hola</p><table><tr><td>Texto</td></tr></table>";
    lib.create(&db, "Original", original)?;
    let open = lib.open.as_mut().unwrap();
    open.dirty = true;
    open.editor = Editor::new("<p>Modificado</p>");
    lib.flush(&db)?;
    assert_eq!(api(&db, "/api/docs/1", None)?["html"], original);
    assert!(
        api(&db, "/api/docs/2", None)?["html"]
            .as_str()
            .unwrap()
            .contains("Modificado")
    );
    Ok(())
}

#[test]
fn document_row_hit_targets() {
    use egui::{Event, Modifiers, PointerButton, RawInput};
    let ctx = egui::Context::default();
    let frame = |events: Vec<Event>| {
        let mut selected = None;
        let mut rect = egui::Rect::NOTHING;
        let _ = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_width(800.);
                    rect = egui::Rect::from_min_size(
                        ui.next_widget_position(),
                        vec2(ui.available_width(), 64.),
                    );
                    selected = document_row(ui, &json!({"title":"Notas","preview":"Una nota"}), 23, false);
                });
            },
        );
        (rect, selected)
    };
    let (r, _) = frame(vec![]);
    let click = |pos| {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(pos), button(true)]);
        frame(vec![button(false)]).1
    };
    for pos in [
        r.left_top() + vec2(2., 2.),
        r.left_top() + vec2(80., 40.),
        r.center(),
        r.right_bottom() - vec2(2., 2.),
    ] {
        assert!(
            matches!(click(pos), Some(Action::Read(23))),
            "click at {pos:?}"
        );
    }
    assert!(matches!(
        click(r.right_center() - vec2(78., 0.)),
        Some(Action::Patch(_))
    ));
}

#[test]
fn gallery_filters_and_sorting() {
    let docs = [
        json!({"id":1,"title":"Zeta","folder":"Curso","tags":"mates, física","words":4}),
        json!({"id":2,"title":"alfa","starred":true,"folder":"Curso","words":9}),
        json!({"id":3,"title":"Borrador","trash":true,"preview":"Física"}),
    ];
    let ids = |filter, folder, tag, query, sort| {
        visible_documents(&docs, filter, folder, tag, query, sort)
            .into_iter().map(|(id, _)| id).collect::<Vec<_>>()
    };
    assert_eq!(ids(0, "", "", "", 1), vec![2, 1]);
    assert_eq!(ids(0, "", "", "", 2), vec![2, 1]);
    assert_eq!(ids(0, "Curso", "física", "", 0), vec![1]);
    assert_eq!(ids(1, "", "", "", 0), vec![2]);
    assert_eq!(ids(2, "", "", "física", 0), vec![3]);
    assert!(ids(2, "", "", "otro", 0).is_empty());
}
