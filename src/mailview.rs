//! Renderizado pasivo de correo. Ningún contenido se ejecuta en un navegador.
use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::{self, Align, Color32 as C, RichText, Ui, text::LayoutJob};
use regex::Regex;
use std::{
    cell::RefCell,
    collections::HashMap,
    io::Read,
    net::{IpAddr, ToSocketAddrs},
    sync::{Arc, LazyLock, mpsc},
};
use url::Url;

static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)<!--.*?-->|<(?:[^<>"']|"[^"]*"|'[^']*')*>|[^<]+|<"#).unwrap()
});
static ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap());
fn decode(s: &str) -> String {
    html_escape::decode_html_entities(s).into_owned()
}
fn color(v: &str) -> Option<C> {
    let s = v.trim().trim_end_matches("!important").trim();
    if let Some(h) = s.strip_prefix('#') {
        let n = match h.len() {
            3 => h.chars().flat_map(|x| [x, x]).collect(),
            6 => h.to_string(),
            _ => return None,
        };
        let rgb = u32::from_str_radix(&n, 16).ok()?;
        return Some(C::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8));
    }
    if s.starts_with("rgb") {
        let mut p = s
            .split_once('(')?
            .1
            .split([',', ')'])
            .map(|x| x.trim().parse::<u8>().ok());
        return Some(C::from_rgb(p.next()??, p.next()??, p.next()??));
    }
    match s {
        "black" => Some(C::BLACK),
        "white" => Some(C::WHITE),
        "blue" => Some(C::BLUE),
        "red" => Some(C::RED),
        "gray" | "grey" => Some(C::GRAY),
        _ => None,
    }
}
fn px(s: &str) -> Option<f32> {
    s.trim()
        .trim_end_matches("px")
        .parse::<f32>()
        .ok()
        .filter(|n| n.is_finite())
}
fn link(s: &str) -> Option<Arc<str>> {
    if s.len() > 8192 {
        return None;
    }
    let u = Url::parse(s).ok()?;
    (matches!(u.scheme(), "http" | "https")
        && u.has_host()
        && u.username().is_empty()
        && u.password().is_none())
    .then(|| Arc::from(u.as_str()))
}
#[derive(Clone)]
struct Style {
    size: f32,
    fg: C,
    bold: bool,
    italic: bool,
    under: bool,
    strike: bool,
    mono: bool,
    align: Align,
    href: Option<Arc<str>>,
    hidden: bool,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            size: 15.,
            fg: C::from_rgb(35, 39, 45),
            bold: false,
            italic: false,
            under: false,
            strike: false,
            mono: false,
            align: Align::Min,
            href: None,
            hidden: false,
        }
    }
}
#[derive(Default)]
struct BoxStyle {
    bg: Option<C>,
    stroke: Option<C>,
    pad: i8,
    radius: u8,
}
struct Pic {
    src: String,
    alt: String,
    width: Option<f32>,
    align: Align,
    href: Option<Arc<str>>,
    tex: Option<egui::TextureHandle>,
}
enum Part {
    Text(LayoutJob, Option<Arc<str>>, Align),
    Image(usize),
    Rule,
    Section(BoxStyle, Vec<Part>),
}
#[derive(Default)]
struct Flow {
    parts: Vec<Part>,
    next: bool,
}
impl Flow {
    fn write(&mut self, s: &str, st: &Style) {
        if st.hidden || st.size == 0. {
            return;
        }
        let s = decode(s);
        let mut t = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if t.is_empty() {
            return;
        }
        if !self.next && s.starts_with(char::is_whitespace) {
            t.insert(0, ' ')
        }
        if s.ends_with(char::is_whitespace) {
            t.push(' ')
        }
        if self.next || !matches!(self.parts.last(),Some(Part::Text(_,href,_)) if *href==st.href) {
            self.parts
                .push(Part::Text(LayoutJob::default(), st.href.clone(), st.align));
        }
        self.next = false;
        if let Some(Part::Text(job, _, _)) = self.parts.last_mut() {
            let family = if st.mono {
                egui::FontFamily::Monospace
            } else if st.bold {
                egui::FontFamily::Name("Bold".into())
            } else {
                egui::FontFamily::Proportional
            };
            let stroke = egui::Stroke::new(1., st.fg);
            job.append(
                &t,
                0.,
                egui::TextFormat {
                    font_id: egui::FontId::new(st.size, family),
                    color: st.fg,
                    italics: st.italic,
                    underline: if st.under { stroke } else { Default::default() },
                    strikethrough: if st.strike {
                        stroke
                    } else {
                        Default::default()
                    },
                    ..Default::default()
                },
            );
        }
    }
}
#[derive(Default)]
struct Frame {
    tag: String,
    style: Style,
    block: bool,
    container: Option<(Flow, BoxStyle)>,
}
fn close(stack: &mut Vec<Frame>, flow: &mut Flow) {
    let f = stack.pop().unwrap();
    if let Some((mut outer, b)) = f.container {
        if !flow.parts.is_empty() {
            outer
                .parts
                .push(Part::Section(b, std::mem::take(&mut flow.parts)))
        }
        *flow = outer;
    }
    flow.next |= f.block;
}
fn parse(html: &str) -> (Vec<Part>, Vec<Pic>) {
    let mut stack = vec![Frame::default()];
    let mut pics = vec![];
    let mut flow = Flow::default();
    let mut rules = HashMap::new();
    let mut img_bytes = 0;
    let mut budget = 200_000usize;
    for token in TOKEN.find_iter(html).take(30_000) {
        let raw = token.as_str();
        if raw.starts_with("<!") {
            continue;
        }
        if !raw.starts_with('<') || raw == "<" {
            let f = stack.last().unwrap();
            if f.tag == "style" {
                for rule in raw.split('}').take(400) {
                    if let Some((name, css)) = rule.split_once('{') {
                        if name.len() < 80 && css.len() < 512 && rules.len() < 400 {
                            rules.insert(name.trim(), css);
                        }
                    }
                }
            }
            if !f.style.hidden {
                let len = {
                    let mut end = budget.min(raw.len());
                    while !raw.is_char_boundary(end) {
                        end -= 1;
                    }
                    end
                };
                flow.write(&raw[..len], &f.style);
                if len < raw.len() || len == budget {
                    flow.next = true;
                    flow.write(
                        "Mensaje muy largo. Consulta la versión de texto.",
                        &Style::default(),
                    );
                    break;
                }
                budget -= len;
            }
            continue;
        }
        let tag = raw[1..]
            .trim_start_matches('/')
            .split([' ', '\t', '\n', '\r', '/', '>'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if raw.starts_with("</") {
            if let Some(idx) = stack.iter().rposition(|f| f.tag == tag).filter(|i| *i > 0) {
                while stack.len() > idx {
                    close(&mut stack, &mut flow)
                }
            }
            continue;
        }
        if stack.len() > 48 {
            break;
        }
        let mut st = stack.last().unwrap().style.clone();
        let mut attrs = HashMap::new();
        for cap in ATTR.captures_iter(raw).take(48) {
            let val = (2..=4).find_map(|i| cap.get(i)).unwrap().as_str();
            attrs.insert(cap[1].to_ascii_lowercase(), decode(val));
        }
        let a = |k: &str| attrs.get(k).map(String::as_str).unwrap_or("");
        let mut b = BoxStyle::default();
        let mut block = matches!(
            tag.as_str(),
            "p" | "div"
                | "center"
                | "table"
                | "tr"
                | "td"
                | "th"
                | "li"
                | "blockquote"
                | "section"
                | "article"
                | "br"
                | "hr"
                | "pre"
        );
        match tag.as_str() {
            "head" | "style" | "script" | "iframe" | "svg" | "object" | "template" | "noscript"
            | "title" | "video" | "audio" => st.hidden = true,
            "a" => {
                st.href = link(a("href"));
                if st.href.is_some() {
                    st.under = true;
                    st.fg = C::from_rgb(26, 104, 219)
                }
            }
            "strong" | "b" | "th" => st.bold = true,
            "em" | "i" => st.italic = true,
            "u" => st.under = true,
            "s" | "del" | "strike" => st.strike = true,
            "code" | "pre" => st.mono = true,
            "center" => st.align = Align::Center,
            "small" => st.size = 12.,
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                st.bold = true;
                block = true;
                st.size = 31. - 2.5 * (tag.as_bytes()[1] - b'0') as f32
            }
            _ => (),
        }
        let mut css = format!(
            "color:{};background-color:{};text-align:{};",
            a("color"),
            a("bgcolor"),
            a("align")
        );
        for name in a("class").split_whitespace().take(6) {
            if let Some(rule) = rules.get(format!(".{name}").as_str()) {
                css.push_str(rule);
                css.push(';')
            }
        }
        css.push_str(a("style"));
        let mut width = px(a("width"));
        for pair in css.to_ascii_lowercase().split(';') {
            let Some((k, v)) = pair.split_once(':') else {
                continue;
            };
            let v = v.trim().trim_end_matches("!important").trim();
            match k.trim() {
                "color" => {
                    if let Some(c) = color(v) {
                        st.fg = c
                    }
                }
                "background" | "background-color" => b.bg = color(v),
                "border" => b.stroke = v.split_whitespace().find_map(color),
                "border-radius" => b.radius = px(v).unwrap_or(0.).min(30.) as u8,
                "padding" => {
                    b.pad = v
                        .split_whitespace()
                        .filter_map(px)
                        .fold(0., f32::max)
                        .min(20.) as i8
                }
                "font-size" => {
                    if let Some(n) = px(v) {
                        st.size = if n <= 0. { 0. } else { n.clamp(11., 42.) }
                    }
                }
                "font-weight" => st.bold = matches!(v, "bold" | "600" | "700" | "800" | "900"),
                "font-style" => st.italic = v == "italic",
                "text-decoration" => {
                    st.under = v.contains("underline");
                    st.strike = v.contains("line-through")
                }
                "text-align" => match v {
                    "left" => st.align = Align::Min,
                    "center" => st.align = Align::Center,
                    "right" => st.align = Align::Max,
                    _ => (),
                },
                "display" if v == "none" => st.hidden = true,
                "visibility" if v == "hidden" => st.hidden = true,
                "width" => width = px(v).or(width),
                _ => (),
            }
        }
        if !st.hidden {
            flow.next |= block;
            if tag == "hr" {
                flow.parts.push(Part::Rule)
            }
            if tag == "li" {
                flow.write("• ", &st)
            }
            if tag == "img"
                && pics.len() < 40
                && width.is_none_or(|x| x > 2.)
                && px(a("height")).is_none_or(|x| x > 2.)
            {
                let src = a("src");
                img_bytes += src.len();
                if img_bytes < 8_000_000 {
                    flow.parts.push(Part::Image(pics.len()));
                    pics.push(Pic {
                        src: src.into(),
                        alt: a("alt").chars().take(120).collect(),
                        align: st.align,
                        width,
                        href: st.href.clone(),
                        tex: None,
                    });
                }
            }
        }
        if matches!(
            tag.as_str(),
            "meta"
                | "link"
                | "base"
                | "img"
                | "hr"
                | "br"
                | "wbr"
                | "input"
                | "source"
                | "col"
                | "area"
                | "embed"
                | "param"
                | "track"
        ) || raw.ends_with("/>")
        {
            continue;
        }
        let container = (!st.hidden && (b.bg.is_some() || b.stroke.is_some()))
            .then(|| (std::mem::take(&mut flow), b));
        stack.push(Frame {
            tag,
            style: st,
            block,
            container,
        });
    }
    while stack.len() > 1 {
        close(&mut stack, &mut flow)
    }
    (flow.parts, pics)
}
fn remote(src: &str) -> Option<Url> {
    let u = Url::parse(&link(src)?).ok()?;
    (u.scheme() == "https" && u.port().is_none() && u.domain().is_some()).then_some(u)
}
fn fetch(url: Url) -> Option<Vec<u8>> {
    let domain = url.domain()?;
    let addr = (domain, 443)
        .to_socket_addrs()
        .ok()?
        .find(|a| match a.ip() {
            IpAddr::V4(v) => {
                !v.is_private()
                    && !v.is_loopback()
                    && !v.is_link_local()
                    && !v.is_multicast()
                    && !v.is_documentation()
                    && !matches!(
                        v.octets(),
                        [0, ..]
                            | [100, 64..=127, ..]
                            | [192, 0, 0, _]
                            | [192, 88, 99, _]
                            | [198, 18..=19, ..]
                            | [240..=255, ..]
                    )
            }
            _ => false,
        })?;
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .resolve(domain, addr)
        .timeout(std::time::Duration::from_secs(6))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let r = client.get(url).send().ok()?;
    if !r.status().is_success() {
        return None;
    }
    let mut bytes = Vec::new();
    r.take(2_097_153).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= 2_097_152).then_some(bytes)
}
fn bitmap(bytes: &[u8]) -> Option<egui::ColorImage> {
    let fmt = image::guess_format(bytes).ok()?;
    if !matches!(fmt, image::ImageFormat::Png | image::ImageFormat::Jpeg) {
        return None;
    }
    let (w, h) = image::ImageReader::with_format(std::io::Cursor::new(bytes), fmt)
        .into_dimensions()
        .ok()?;
    if w < 2 || h < 2 || u64::from(w) * u64::from(h) > 8_000_000 {
        return None;
    }
    let img = image::load_from_memory_with_format(bytes, fmt).ok()?;
    let img = if w > 960 || h > 960 {
        img.thumbnail(960, 960)
    } else {
        img
    };
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as _, img.height() as _],
        &img.into_rgba8(),
    ))
}
struct View {
    parts: Vec<Part>,
    pics: Vec<Pic>,
    ask: Option<Arc<str>>,
    requested: bool,
    rx: mpsc::Receiver<(usize, egui::ColorImage)>,
    tx: mpsc::Sender<(usize, egui::ColorImage)>,
}
impl View {
    fn new(html: &str, ctx: &egui::Context, auto_images: bool) -> Self {
        let (parts, pics) = parse(html);
        let (tx, rx) = mpsc::channel();
        let v = Self {
            parts,
            pics,
            ask: None,
            requested: auto_images,
            tx,
            rx,
        };
        v.load(ctx, false);
        if auto_images {
            v.load(ctx, true);
        }
        v
    }
    fn load(&self, ctx: &egui::Context, online: bool) {
        let sources: Vec<_> = self
            .pics
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                if online {
                    remote(&p.src).is_some()
                } else {
                    p.src.starts_with("data:image/")
                }
            })
            .take(16)
            .map(|(i, p)| (i, p.src.clone()))
            .collect();
        if sources.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut pixels = 0;
            for (i, s) in sources {
                let bytes = if online {
                    remote(&s).and_then(fetch)
                } else {
                    s.split_once(";base64,")
                        .and_then(|(_, v)| STANDARD.decode(v).ok())
                };
                if let Some(img) = bytes.and_then(|v| bitmap(&v)) {
                    pixels += img.pixels.len();
                    if pixels > 5_000_000 || tx.send((i, img)).is_err() {
                        break;
                    }
                    ctx.request_repaint()
                }
            }
        });
    }
    fn draw(&mut self, ui: &mut Ui) {
        while let Ok((i, img)) = self.rx.try_recv() {
            self.pics[i].tex = Some(ui.ctx().load_texture(
                format!("correo-{i}"),
                img,
                Default::default(),
            ));
        }
        if !self.requested && self.pics.iter().any(|p| remote(&p.src).is_some()) {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Cargar imágenes externas").clicked() {
                    self.requested = true;
                    self.load(ui.ctx(), true)
                }
                ui.small("El remitente podría saber que has abierto el mensaje.");
            });
        }
        if self.parts.is_empty() {
            ui.small("El mensaje no tiene elementos compatibles. Consulta la versión de texto.");
            return;
        }
        let width = ui.available_width().clamp(100., 720.);
        ui.vertical_centered(|ui| {
            egui::Frame::new()
                .fill(C::WHITE)
                .corner_radius(10)
                .inner_margin(16)
                .show(ui, |ui| {
                    ui.set_width(width - 32.);
                    ui.spacing_mut().item_spacing.y = 6.;
                    render(ui, &self.parts, &self.pics, &mut self.ask);
                });
        });
        if let Some(url) = self.ask.clone() {
            egui::Window::new("Abrir enlace externo")
                .id(ui.id().with("enlace"))
                .collapsible(false)
                .resizable(false)
                .default_width(400.)
                .show(ui.ctx(), |ui| {
                    ui.label("Comprueba el destino antes de continuar.");
                    if let Ok(u) = Url::parse(&url) {
                        ui.strong(u.host_str().unwrap_or_default());
                    }
                    egui::ScrollArea::vertical()
                        .max_height(130.)
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(url.as_ref()).wrap().selectable(true));
                        });
                    ui.horizontal(|ui| {
                        if ui.button("Cancelar").clicked() {
                            self.ask = None
                        }
                        if ui.button("Copiar").clicked() {
                            ui.ctx().copy_text(url.to_string())
                        }
                        if ui.button("Abrir navegador").clicked() {
                            let _ = webbrowser::open(&url);
                            self.ask = None
                        }
                    });
                });
        }
    }
}
fn render(ui: &mut Ui, parts: &[Part], pics: &[Pic], ask: &mut Option<Arc<str>>) {
    for part in parts {
        let (resp, target) = match part {
            Part::Rule => {
                ui.separator();
                continue;
            }
            Part::Section(b, children) => {
                if let (Some(bg), [Part::Text(text, Some(href), align)]) =
                    (b.bg, children.as_slice())
                {
                    let response = ui
                        .with_layout(egui::Layout::top_down(*align), |ui| {
                            ui.spacing_mut().button_padding = egui::vec2(
                                f32::from(b.pad).max(16.),
                                f32::from(b.pad).clamp(7., 14.),
                            );
                            ui.add(
                                egui::Button::new(text.clone())
                                    .fill(bg)
                                    .stroke(egui::Stroke::NONE)
                                    .corner_radius(b.radius)
                                    .wrap(),
                            )
                        })
                        .inner;
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(href.as_ref())
                        .clicked()
                    {
                        *ask = Some(href.clone())
                    }
                    continue;
                }
                let pad = f32::from(b.pad).min((ui.available_width() - 100.).max(0.) / 2.);
                egui::Frame::new()
                    .fill(b.bg.unwrap_or(C::TRANSPARENT))
                    .stroke(egui::Stroke::new(1., b.stroke.unwrap_or(C::TRANSPARENT)))
                    .corner_radius(b.radius)
                    .inner_margin(pad)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width().max(48.));
                        render(ui, children, pics, ask);
                    });
                continue;
            }
            Part::Image(i) => {
                let p = &pics[*i];
                let r = ui
                    .with_layout(egui::Layout::top_down(p.align), |ui| {
                        if let Some(t) = &p.tex {
                            let w = p
                                .width
                                .unwrap_or(t.size_vec2().x)
                                .min(ui.available_width())
                                .max(1.);
                            let size =
                                t.size_vec2() * (w / t.size_vec2().x).min(640. / t.size_vec2().y);
                            ui.add(egui::Image::new((t.id(), size)).sense(egui::Sense::click()))
                        } else {
                            ui.add(
                                egui::Label::new(RichText::new(&p.alt).strong().color(C::GRAY))
                                    .sense(egui::Sense::click()),
                            )
                        }
                    })
                    .inner;
                (r, &p.href)
            }
            Part::Text(job, target, align) => {
                let l = egui::Label::new(job.clone()).wrap().halign(*align);
                let l = if target.is_some() {
                    l.sense(egui::Sense::click()).selectable(false)
                } else {
                    l.selectable(true)
                };
                (
                    ui.with_layout(egui::Layout::top_down(*align), |ui| ui.add(l))
                        .inner,
                    target,
                )
            }
        };
        if let Some(href) = target {
            if resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(href.as_ref())
                .clicked()
            {
                *ask = Some(href.clone())
            }
        }
    }
}
thread_local! {static CACHE:RefCell<Option<(String,View)>>=const{RefCell::new(None)};}
pub fn show(ui: &mut Ui, html: &str) {
    show_with_images(ui, html, false)
}

pub fn show_with_images(ui: &mut Ui, html: &str, auto_images: bool) {
    CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let key = format!("{}:{html}", u8::from(auto_images));
        if cache.as_ref().is_none_or(|(cached, _)| cached != &key) {
            *cache = Some((key, View::new(html, ui.ctx(), auto_images)))
        }
        cache.as_mut().unwrap().1.draw(ui)
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn passive() {
        let (p, img) = parse(
            "<head><style>.x{color:#abcdef}</style></head><script>hidden</script><div style='display:none'>hidden</div><p class='x'>Hola &amp; mundo</p><img width='1' src='https://example.org/a'>",
        );
        assert!(img.is_empty());
        assert!(
            matches!(&p[..],[Part::Text(j,None,_)] if j.text=="Hola & mundo"&&j.sections[0].format.color==C::from_rgb(171,205,239))
        );
        assert!(link("javascript:alert(1)").is_none());
        assert!(link("file:///C:/test").is_none());
        assert!(remote("https://127.0.0.1/a").is_none());
    }
    #[test]
    fn alert() {
        let (p, _) = parse(
            "<center><a style='background-color:#1a73e8;color:white;padding:10px' href='https://example.org/'>Revisar</a></center>",
        );
        assert!(
            matches!(&p[..],[Part::Section(b,inner)] if b.bg.is_some()&&matches!(&inner[..],[Part::Text(_,Some(_),Align::Center)]))
        );
    }

    #[test]
    fn dibuja_correo() {
        let ctx = egui::Context::default();
        let _=ctx.run(Default::default(),|ctx|{
 egui::CentralPanel::default().show(ctx,|ui|{
 let start=ui.cursor().min.y; show(ui,r##"<table width="100%" bgcolor="#fff"><tr><td align="center"><div style="font-size:0"><span style="font-size:18px">Inicio de sesión</span></div><a href="https://example.org" style="background:#2180df;color:white;padding:12px">Ver actividad</a></td></tr></table>"##);
 assert!(ui.cursor().min.y-start<400.);
 });
 });
    }
}
