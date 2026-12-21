use eframe::egui::{self, Color32 as C, vec2};
use rusqlite::Connection;
use std::cell::Cell;
thread_local! {static DARK:Cell<bool>=const{Cell::new(false)};}
thread_local! {static CONTRAST:Cell<bool>=const{Cell::new(false)};}
pub fn set_contrast(on: bool) {
    CONTRAST.set(on);
}
pub fn contrast() -> bool {
    CONTRAST.get()
}
pub fn dark() -> bool {
    DARK.get()
}
pub fn choose(day: C, night: C) -> C {
    if dark() { night } else { day }
}
pub fn bg() -> C {
    choose(C::from_rgb(241, 245, 251), C::from_rgb(14, 20, 34))
}
pub fn panel() -> C {
    choose(C::WHITE, C::from_rgb(25, 34, 52))
}
pub fn ink() -> C {
    if contrast() {
        return choose(C::BLACK, C::WHITE);
    }
    choose(C::from_rgb(24, 36, 61), C::from_rgb(235, 241, 253))
}
pub fn muted() -> C {
    if contrast() {
        return choose(C::from_rgb(35, 45, 65), C::from_rgb(225, 233, 248));
    }
    choose(C::from_rgb(82, 99, 128), C::from_rgb(168, 185, 211))
}
pub fn accent() -> C {
    choose(crate::BLUE, C::from_rgb(133, 187, 255))
}
pub fn soft() -> C {
    choose(C::from_rgb(219, 232, 255), C::from_rgb(37, 64, 104))
}
pub fn hover() -> C {
    choose(C::from_rgb(230, 239, 254), C::from_rgb(41, 54, 79))
}
pub fn line() -> C {
    if contrast() {
        return choose(C::from_rgb(110, 125, 155), C::from_rgb(150, 170, 205));
    }
    choose(C::from_rgb(221, 230, 242), C::from_rgb(49, 62, 86))
}
pub fn text(c: C) -> C {
    if !dark() {
        return c;
    }
    if c == crate::INK {
        return ink();
    }
    if c.r() as u16 + c.g() as u16 + (c.b() as u16) < 430 {
        crate::mix(c..=C::WHITE, 0.42)
    } else {
        c
    }
}
pub fn apply(ctx: &egui::Context, dark: bool) {
    DARK.set(dark);
    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    ctx.set_visuals(if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    });
    ctx.style_mut(|s| {
        s.spacing.item_spacing = vec2(8., 7.);
        s.spacing.button_padding = vec2(10., 6.);
        s.animation_time=0.18;
        s.spacing.interact_size.y = 32.;
        s.text_styles
            .insert(egui::TextStyle::Small, egui::FontId::proportional(13.));
        for style in [egui::TextStyle::Button, egui::TextStyle::Body] {
            s.text_styles.insert(style, egui::FontId::proportional(15.));
        }
        s.text_styles.insert(
            egui::TextStyle::Heading,
            egui::FontId::new(21., egui::FontFamily::Name("Bold".into())),
        );
        let v = &mut s.visuals;
        v.window_corner_radius=18.into();
        v.window_stroke=egui::Stroke::new(1.,line());
        v.widgets.inactive.bg_stroke=egui::Stroke::new(1.,choose(C::from_white_alpha(210),C::from_white_alpha(36)));
        v.panel_fill = bg();
        v.window_fill = panel();
        v.extreme_bg_color = choose(C::from_rgb(249, 251, 255), C::from_rgb(17, 25, 42));
        v.widgets.noninteractive.bg_stroke.color = line();
        v.widgets.noninteractive.fg_stroke.color = ink();
        v.widgets.inactive.fg_stroke.color = ink();
        v.widgets.inactive.weak_bg_fill =
            choose(C::from_rgb(227, 235, 249), C::from_rgb(39, 51, 74));
        v.widgets.hovered.weak_bg_fill = hover();
        v.widgets.hovered.expansion=1.5;
        v.widgets.hovered.bg_stroke=egui::Stroke::new(1.,accent());
        v.widgets.active.bg_stroke.color = accent();
        v.selection.bg_fill = soft();
        v.selection.stroke.color = accent();
        v.hyperlink_color = accent();
        v.widgets.inactive.corner_radius = 12.into();
        v.widgets.hovered.corner_radius = 12.into();
        v.widgets.active.corner_radius = 12.into();
    });
}
pub fn saved(db: &Connection) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM brisa_flags WHERE name='dark')",
        [],
        |r| r.get(0),
    )
    .unwrap_or(false)
}
pub fn switch(ui: &mut egui::Ui, db: &Connection) {
    let name = if dark() { "Modo claro" } else { "Modo oscuro" };
    let (r, resp) = ui.allocate_exact_size(vec2(133., 36.), egui::Sense::click());
    let p = ui.painter();
    p.rect_filled(r, 10, if resp.hovered() { hover() } else { panel() });
    let c = r.left_center() + vec2(19., 0.);
    if dark() {
        p.circle_filled(c, 4.7, C::from_rgb(255, 201, 91));
        for i in 0..8 {
            let d = egui::Vec2::angled(i as f32 * std::f32::consts::FRAC_PI_4);
            p.line_segment([c + d * 7., c + d * 9.], (1.6, C::from_rgb(255, 201, 91)));
        }
    } else {
        p.circle_filled(c, 8., crate::BLUE);
        p.circle_filled(
            c + vec2(3.8, -3.5),
            7.,
            if resp.hovered() { hover() } else { panel() },
        );
    }
    p.text(
        c + vec2(16., 0.),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(14.),
        ink(),
    );
    if resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        let next = !dark();
        let sql = if next {
            "INSERT OR IGNORE INTO brisa_flags VALUES('dark')"
        } else {
            "DELETE FROM brisa_flags WHERE name='dark'"
        };
        if db.execute(sql, []).is_ok() {
            apply(ui.ctx(), next);
            ui.ctx().request_repaint();
        }
    }
}
pub fn icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/brisa.png")).expect("Logo de Brisa")
}
pub fn logo(ui: &mut egui::Ui, size: f32) {
    let id = egui::Id::new("brisa_logo");
    let tex = ui
        .ctx()
        .data(|d| d.get_temp::<egui::TextureHandle>(id))
        .unwrap_or_else(|| {
            let image = icon();
            let t = ui.ctx().load_texture(
                "Brisa",
                egui::ColorImage::from_rgba_unmultiplied(
                    [image.width as usize, image.height as usize],
                    &image.rgba,
                ),
                egui::TextureOptions::LINEAR,
            );
            ui.ctx().data_mut(|d| d.insert_temp(id, t.clone()));
            t
        });
    ui.image((tex.id(), vec2(size, size)));
}

pub fn folder(p: &egui::Painter, c: egui::Pos2, kind: usize, color: C) {
    let point = |x, y| c + vec2(x, y);
    let path = |pts: &[(f32, f32)]| {
        p.add(egui::Shape::line(
            pts.iter().map(|&(x, y)| point(x, y)).collect(),
            egui::Stroke::new(1.55, color),
        ));
    };
    match kind {
        0 => {
            path(&[
                (-8., 0.),
                (-5., -6.),
                (5., -6.),
                (8., 0.),
                (8., 6.),
                (-8., 6.),
                (-8., 0.),
                (-3., 0.),
                (-2., 2.),
                (2., 2.),
                (3., 0.),
                (8., 0.),
            ]);
        }
        1 => {
            let star: Vec<_> = (0..=10)
                .map(|i| {
                    c + egui::Vec2::angled((i as f32 * 0.2 - 0.5) * std::f32::consts::PI)
                        * if i % 2 == 0 { 8. } else { 4. }
                })
                .collect();
            p.add(egui::Shape::line(star, egui::Stroke::new(1.5, color)));
        }
        2 => {
            path(&[(-8., -6.), (8., 0.), (-8., 6.), (-5., 0.), (-8., -6.)]);
            path(&[(-5., 0.), (6., 0.)]);
        }
        3 => {
            path(&[
                (-5., -8.),
                (2., -8.),
                (6., -4.),
                (6., 8.),
                (-5., 8.),
                (-5., -8.),
            ]);
            path(&[(-2., 0.), (3., 0.)]);
            path(&[(-2., 4.), (2., 4.)]);
        }
        4 => {
            path(&[(-7., -3.), (-7., 7.), (7., 7.), (7., -3.)]);
            path(&[(-8., -6.), (8., -6.), (8., -3.), (-8., -3.), (-8., -6.)]);
            path(&[(-3., 1.), (3., 1.)]);
        }
        _ => {
            path(&[(-6., -4.), (-5., 7.), (5., 7.), (6., -4.)]);
            path(&[(-8., -4.), (8., -4.)]);
            path(&[(-3., -7.), (3., -7.)]);
            for x in [-2., 2.] {
                path(&[(x, -1.), (x, 4.)]);
            }
        }
    }
}

pub fn action(ui:&mut egui::Ui,title:&str)->egui::Response {
    let key=ui.next_auto_id().with("brisa-hover");
    let over=ui.data(|d|d.get_temp::<bool>(key).unwrap_or(false));
    let t=ui.ctx().animate_bool_with_time(key,over,0.16);
    let fill=crate::mix(C::from_rgb(35,87,193)..=C::from_rgb(17,113,139),t);
    let r=ui.add(egui::Button::new(egui::RichText::new(title).strong().color(C::WHITE)).fill(fill).corner_radius(15.));
    glint(ui,&r);
    if over!=r.hovered(){ui.data_mut(|d|d.insert_temp(key,r.hovered()));ui.ctx().request_repaint();}
    r
}

// El fondo se interpola en una malla fija. No se lee el escritorio ni se
// recalculan filtros de desenfoque para cada fila al desplazar la lista.
thread_local! { static GLASS: Cell<u8> = const { Cell::new(50) }; }
pub fn transparency()->u8 { GLASS.get() }
pub fn set_transparency(value:u8){ GLASS.set(value.min(75)); }
pub fn layer(color:C, opacity:f32)->C {
    if contrast() || transparency()==0 {return color;}
    C::from_rgba_unmultiplied(color.r(),color.g(),color.b(),(255.*opacity.clamp(0.,1.)).round() as u8)
}
pub fn backdrop(ctx:&egui::Context) {
    if contrast(){return;}
    let opacity=1.-f32::from(transparency())/100.;
    let rect=ctx.screen_rect();
    let mut mesh=egui::Mesh::default();
    let n=20u32;
    for y in 0..=n {
        for x in 0..=n {
            let u=x as f32/n as f32;
            let v=y as f32/n as f32;
            let mut color=bg();
            for (cx,cy,tint) in [
                (0.03,0.12,choose(C::from_rgb(176,216,255),C::from_rgb(24,66,103))),
                (0.78,0.02,choose(C::from_rgb(221,201,255),C::from_rgb(58,43,99))),
                (0.90,0.87,choose(C::from_rgb(173,239,231),C::from_rgb(13,71,79))),
            ] {
                let w=(-9.0*((u-cx).powi(2)+(v-cy).powi(2))).exp();
                color=crate::mix(color..=tint,w);
            }
            mesh.colored_vertex(rect.min+vec2(u*rect.width(),v*rect.height()),layer(color,opacity));
            if x<n && y<n {
                let a=y*(n+1)+x;
                mesh.add_triangle(a,a+1,a+n+1);
                mesh.add_triangle(a+1,a+n+2,a+n+1);
            }
        }
    }
    ctx.layer_painter(egui::LayerId::background()).add(egui::Shape::mesh(mesh));
}

pub fn glass(opaque:bool)->egui::Frame {
    let tint=if contrast(){panel()} else {
        choose(C::from_white_alpha(if opaque{114}else{58}),
            C::from_rgba_unmultiplied(23,34,56,if opaque{103}else{49}))
    };
    egui::Frame::new().fill(tint).corner_radius(19)
        .stroke(egui::Stroke::new(1.,if contrast(){line()}else{choose(C::from_white_alpha(232),C::from_white_alpha(44))}))
        .shadow(egui::epaint::Shadow{offset:[0,4],blur:14,spread:0,color:C::from_black_alpha(if dark(){34}else{14})})
}

pub fn glint(ui:&egui::Ui,response:&egui::Response) {
    if contrast(){return;}
    let r=response.rect.shrink(0.7);
    if r.width()<30. || r.height()<16.{return;}
    let h=ui.ctx().animate_bool_with_time(response.id.with("gloss"),response.hovered(),0.18);
    let p=ui.painter();
    let radius=(r.height()/2.).min(18.);
    p.rect_stroke(r,radius,egui::Stroke::new(1.,C::from_white_alpha((40.+h*54.) as u8)),egui::StrokeKind::Inside);
    let start=r.left()+radius;
    let end=r.right()-radius;
    let cx=start+(end-start)*(0.28+0.38*h);
    for i in 0..16 {
        let u=i as f32/16.;
        let x=egui::lerp(start..=end,u);
        let a=(1.-(x-cx).abs()/r.width()*1.8).max(0.);
        p.line_segment([egui::pos2(x,r.top()+0.6),egui::pos2(egui::lerp(start..=end,u+1./16.),r.top()+0.6)],(1.2,C::from_white_alpha((a*155.) as u8)));
    }
}

#[test]
fn glass_alpha_preserves_contrast(){
    set_contrast(false);
    set_transparency(50);
    assert_eq!(layer(C::WHITE,0.5).a(),128);
    set_transparency(0);
    assert_eq!(layer(C::WHITE,0.5).a(),255);
    set_transparency(50);
    set_contrast(true);
    assert_eq!(layer(C::WHITE,0.5).a(),255);
    set_contrast(false);
}
