//! Tipografías incluidas en la aplicación. Todas las familias están integradas
//! en el binario y se exportan por su nombre CSS canónico.
use eframe::egui::FontFamily;

pub struct Face {
    pub name: &'static str,
    pub generic: &'static str,
    pub aliases: &'static [&'static str],
    pub regular: &'static [u8],
    pub bold: &'static [u8],
}

macro_rules! face {
    ($name:expr, $generic:expr, $aliases:expr, $regular:expr, $bold:expr) => {
        Face {
            name: $name,
            generic: $generic,
            aliases: $aliases,
            regular: include_bytes!(concat!("../fonts/", $regular)),
            bold: include_bytes!(concat!("../fonts/", $bold)),
        }
    };
}

pub static FACES: &[Face] = &[
    face!(
        "Liberation Sans",
        "sans-serif",
        &["arial", "helvetica", "helvetica neue", "sans-serif", "system-ui"],
        "LiberationSans-Regular.ttf",
        "LiberationSans-Bold.ttf"
    ),
    face!(
        "Liberation Serif",
        "serif",
        &["times new roman", "times", "serif", "times-roman"],
        "LiberationSerif-Regular.ttf",
        "LiberationSerif-Bold.ttf"
    ),
    face!(
        "Liberation Mono",
        "monospace",
        &["courier new", "courier", "consolas", "monospace"],
        "LiberationMono-Regular.ttf",
        "LiberationMono-Bold.ttf"
    ),
    face!(
        "Carlito",
        "sans-serif",
        &["calibri"],
        "Carlito-Regular.ttf",
        "Carlito-Bold.ttf"
    ),
    face!(
        "Caladea",
        "serif",
        &["cambria"],
        "Caladea-Regular.ttf",
        "Caladea-Bold.ttf"
    ),
    face!(
        "Gelasio",
        "serif",
        &["georgia"],
        "Gelasio-Regular.ttf",
        "Gelasio-Bold.ttf"
    ),
    face!(
        "Cousine",
        "monospace",
        &[],
        "Cousine-Regular.ttf",
        "Cousine-Bold.ttf"
    ),
    face!(
        "Tinos",
        "serif",
        &[],
        "Tinos-Regular.ttf",
        "Tinos-Bold.ttf"
    ),
    face!(
        "Arimo",
        "sans-serif",
        &[],
        "Arimo-Regular.ttf",
        "Arimo-Bold.ttf"
    ),
    face!(
        "Comic Neue",
        "cursive",
        &["comic sans", "comic sans ms"],
        "ComicNeue-Regular.ttf",
        "ComicNeue-Bold.ttf"
    ),
    face!(
        "Roboto",
        "sans-serif",
        &[],
        "Roboto-Regular.ttf",
        "Roboto-Bold.ttf"
    ),
    face!(
        "Open Sans",
        "sans-serif",
        &[],
        "OpenSans-Regular.ttf",
        "OpenSans-Bold.ttf"
    ),
    face!(
        "Montserrat",
        "sans-serif",
        &[],
        "Montserrat-Regular.ttf",
        "Montserrat-Bold.ttf"
    ),
    face!("Lato", "sans-serif", &[], "Lato-Regular.ttf", "Lato-Bold.ttf"),
    face!(
        "Poppins",
        "sans-serif",
        &[],
        "Poppins-Regular.ttf",
        "Poppins-Bold.ttf"
    ),
    face!(
        "Merriweather",
        "serif",
        &[],
        "Merriweather-Regular.ttf",
        "Merriweather-Bold.ttf"
    ),
    face!(
        "Lora",
        "serif",
        &[],
        "Lora-Regular.ttf",
        "Lora-Bold.ttf"
    ),
    face!(
        "Playfair Display",
        "serif",
        &[],
        "PlayfairDisplay-Regular.ttf",
        "PlayfairDisplay-Bold.ttf"
    ),
    face!(
        "Raleway",
        "sans-serif",
        &[],
        "Raleway-Regular.ttf",
        "Raleway-Bold.ttf"
    ),
    face!(
        "Nunito",
        "sans-serif",
        &[],
        "Nunito-Regular.ttf",
        "Nunito-Bold.ttf"
    ),
    face!(
        "Oswald",
        "sans-serif",
        &[],
        "Oswald-Regular.ttf",
        "Oswald-Bold.ttf"
    ),
    face!(
        "EB Garamond",
        "serif",
        &[],
        "EBGaramond-Regular.ttf",
        "EBGaramond-Bold.ttf"
    ),
    face!(
        "Libre Baskerville",
        "serif",
        &[],
        "LibreBaskerville-Regular.ttf",
        "LibreBaskerville-Bold.ttf"
    ),
    face!(
        "Source Sans 3",
        "sans-serif",
        &[],
        "SourceSans3-Regular.ttf",
        "SourceSans3-Bold.ttf"
    ),
    face!(
        "Noto Sans",
        "sans-serif",
        &[],
        "NotoSans-Regular.ttf",
        "NotoSans-Bold.ttf"
    ),
    face!(
        "Noto Serif",
        "serif",
        &[],
        "NotoSerif-Regular.ttf",
        "NotoSerif-Bold.ttf"
    ),
    face!(
        "Work Sans",
        "sans-serif",
        &[],
        "WorkSans-Regular.ttf",
        "WorkSans-Bold.ttf"
    ),
    face!(
        "DM Sans",
        "sans-serif",
        &[],
        "DMSans-Regular.ttf",
        "DMSans-Bold.ttf"
    ),
    face!(
        "Libre Franklin",
        "sans-serif",
        &[],
        "LibreFranklin-Regular.ttf",
        "LibreFranklin-Bold.ttf"
    ),
    face!(
        "Josefin Sans",
        "sans-serif",
        &[],
        "JosefinSans-Regular.ttf",
        "JosefinSans-Bold.ttf"
    ),
    face!(
        "Rubik",
        "sans-serif",
        &[],
        "Rubik-Regular.ttf",
        "Rubik-Bold.ttf"
    ),
    face!(
        "Karla",
        "sans-serif",
        &[],
        "Karla-Regular.ttf",
        "Karla-Bold.ttf"
    ),
    face!(
        "Mulish",
        "sans-serif",
        &[],
        "Mulish-Regular.ttf",
        "Mulish-Bold.ttf"
    ),
    face!(
        "Manrope",
        "sans-serif",
        &[],
        "Manrope-Regular.ttf",
        "Manrope-Bold.ttf"
    ),
    face!(
        "Outfit",
        "sans-serif",
        &[],
        "Outfit-Regular.ttf",
        "Outfit-Bold.ttf"
    ),
    face!(
        "Space Grotesk",
        "sans-serif",
        &[],
        "SpaceGrotesk-Regular.ttf",
        "SpaceGrotesk-Bold.ttf"
    ),
    face!(
        "Bitter",
        "serif",
        &[],
        "Bitter-Regular.ttf",
        "Bitter-Bold.ttf"
    ),
    face!(
        "Crimson Pro",
        "serif",
        &[],
        "CrimsonPro-Regular.ttf",
        "CrimsonPro-Bold.ttf"
    ),
    face!(
        "Inter",
        "sans-serif",
        &[],
        "Inter-Regular.ttf",
        "Inter-Bold.ttf"
    ),
    face!(
        "Archivo",
        "sans-serif",
        &[],
        "Archivo-Regular.ttf",
        "Archivo-Bold.ttf"
    ),
    face!(
        "Quicksand",
        "sans-serif",
        &[],
        "Quicksand-Regular.ttf",
        "Quicksand-Bold.ttf"
    ),
    face!(
        "Caveat",
        "cursive",
        &[],
        "Caveat-Regular.ttf",
        "Caveat-Bold.ttf"
    ),
    face!(
        "Dancing Script",
        "cursive",
        &[],
        "DancingScript-Regular.ttf",
        "DancingScript-Bold.ttf"
    ),
    face!(
        "Ubuntu",
        "sans-serif",
        &[],
        "Ubuntu-Regular.ttf",
        "Ubuntu-Bold.ttf"
    ),
    face!(
        "Crimson Text",
        "serif",
        &["crimson"],
        "CrimsonText-Regular.ttf",
        "CrimsonText-Bold.ttf"
    ),
    face!(
        "PT Sans",
        "sans-serif",
        &[],
        "PT_Sans-Web-Regular.ttf",
        "PT_Sans-Web-Bold.ttf"
    ),
    face!(
        "PT Serif",
        "serif",
        &[],
        "PT_Serif-Web-Regular.ttf",
        "PT_Serif-Web-Bold.ttf"
    ),
    face!(
        "Fira Sans",
        "sans-serif",
        &[],
        "FiraSans-Regular.ttf",
        "FiraSans-Bold.ttf"
    ),
    face!(
        "IBM Plex Serif",
        "serif",
        &[],
        "IBMPlexSerif-Regular.ttf",
        "IBMPlexSerif-Bold.ttf"
    ),
    face!(
        "IBM Plex Mono",
        "monospace",
        &[],
        "IBMPlexMono-Regular.ttf",
        "IBMPlexMono-Bold.ttf"
    ),
    face!("Cardo", "serif", &[], "Cardo-Regular.ttf", "Cardo-Bold.ttf"),
    face!(
        "Cantarell",
        "sans-serif",
        &[],
        "Cantarell-Regular.ttf",
        "Cantarell-Bold.ttf"
    ),
    face!("Scada", "sans-serif", &[], "Scada-Regular.ttf", "Scada-Bold.ttf"),
    face!(
        "Spectral",
        "serif",
        &[],
        "Spectral-Regular.ttf",
        "Spectral-Bold.ttf"
    ),
    face!(
        "Titillium Web",
        "sans-serif",
        &["titillium"],
        "TitilliumWeb-Regular.ttf",
        "TitilliumWeb-Bold.ttf"
    ),
    face!(
        "Philosopher",
        "sans-serif",
        &[],
        "Philosopher-Regular.ttf",
        "Philosopher-Bold.ttf"
    ),
    face!("Prompt", "sans-serif", &[], "Prompt-Regular.ttf", "Prompt-Bold.ttf"),
    face!(
        "Quattrocento",
        "serif",
        &[],
        "Quattrocento-Regular.ttf",
        "Quattrocento-Bold.ttf"
    ),
    face!(
        "Rajdhani",
        "sans-serif",
        &[],
        "Rajdhani-Regular.ttf",
        "Rajdhani-Bold.ttf"
    ),
    face!("Amiri", "serif", &[], "Amiri-Regular.ttf", "Amiri-Bold.ttf"),
    face!(
        "Enriqueta",
        "serif",
        &[],
        "Enriqueta-Regular.ttf",
        "Enriqueta-Bold.ttf"
    ),
    face!(
        "Economica",
        "sans-serif",
        &[],
        "Economica-Regular.ttf",
        "Economica-Bold.ttf"
    ),
    face!("Hind", "sans-serif", &[], "Hind-Regular.ttf", "Hind-Bold.ttf"),
    face!(
        "Cabin Condensed",
        "sans-serif",
        &["cabin"],
        "CabinCondensed-Regular.ttf",
        "CabinCondensed-Bold.ttf"
    ),
    face!(
        "Bebas Neue",
        "sans-serif",
        &["bebas"],
        "BebasNeue-Regular.ttf",
        "BebasNeue-Regular.ttf"
    ),
    face!(
        "Pacifico",
        "cursive",
        &[],
        "Pacifico-Regular.ttf",
        "Pacifico-Regular.ttf"
    ),
    face!(
        "Lobster",
        "cursive",
        &[],
        "Lobster-Regular.ttf",
        "Lobster-Regular.ttf"
    ),
    face!(
        "Great Vibes",
        "cursive",
        &[],
        "GreatVibes-Regular.ttf",
        "GreatVibes-Regular.ttf"
    ),
    face!(
        "Sacramento",
        "cursive",
        &[],
        "Sacramento-Regular.ttf",
        "Sacramento-Regular.ttf"
    ),
    face!(
        "Bangers",
        "cursive",
        &[],
        "Bangers-Regular.ttf",
        "Bangers-Regular.ttf"
    ),
    face!(
        "Courgette",
        "cursive",
        &[],
        "Courgette-Regular.ttf",
        "Courgette-Regular.ttf"
    ),
    face!(
        "Patrick Hand",
        "cursive",
        &["patrick-hand"],
        "PatrickHand-Regular.ttf",
        "PatrickHand-Regular.ttf"
    ),

];

fn clean(s: &str) -> String {
    s.split(',')
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches(['\'', '"'])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Devuelve la familia exacta o una aproximación por nombre genérico.
pub fn find(css: &str) -> usize {
    let value = clean(css);
    if value.is_empty() {
        return 0;
    }
    for (i, face) in FACES.iter().enumerate() {
        if face.name.eq_ignore_ascii_case(&value)
            || face.aliases.iter().any(|a| a.eq_ignore_ascii_case(&value))
        {
            return i;
        }
    }
    if value.contains("mono") || value.contains("courier") || value.contains("consolas") {
        2
    } else if (value.contains("serif") && !value.contains("sans"))
        || value.contains("times")
        || value.contains("georgia")
        || value.contains("garamond")
        || value.contains("baskerville")
        || value.contains("cambria")
    {
        1
    } else {
        0
    }
}

/// Nombre canónico si la fuente se reconoce, para conservarlo en DOCX.
pub fn canonical(css: &str) -> &'static str {
    let value = clean(css);
    for face in FACES {
        if face.name.eq_ignore_ascii_case(&value)
            || face.aliases.iter().any(|a| a.eq_ignore_ascii_case(&value))
        {
            return face.name;
        }
    }
    ""
}

pub fn face(index: usize) -> &'static Face {
    FACES.get(index).unwrap_or(&FACES[0])
}

pub fn family(index: usize, bold: bool) -> FontFamily {
    let f = face(index);
    FontFamily::Name(
        if bold {
            format!("{} Bold", f.name)
        } else {
            f.name.to_owned()
        }
        .into(),
    )
}

/// Registra todas las familias y sus variantes en negrita.
pub fn install(fonts: &mut eframe::egui::FontDefinitions) {
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (i, f) in FACES.iter().enumerate() {
        let regular_key = format!("font-{i}-regular");
        let bold_key = format!("font-{i}-bold");
        fonts
            .font_data
            .insert(regular_key.clone(), eframe::egui::FontData::from_static(f.regular).into());
        fonts
            .font_data
            .insert(bold_key.clone(), eframe::egui::FontData::from_static(f.bold).into());
        let mut regular = fallback.clone();
        regular.insert(0, regular_key.into());
        fonts
            .families
            .insert(FontFamily::Name(f.name.into()), regular);
        let mut bold = fallback.clone();
        bold.insert(0, bold_key.into());
        bold.insert(1, format!("font-{i}-regular").into());
        fonts
            .families
            .insert(FontFamily::Name(format!("{} Bold", f.name).into()), bold);
    }
    // Alias estables usados por la interfaz y por documentos anteriores.
    for (alias, face, bold) in [
        ("Bold", 0, true),
        ("Serif", 1, false),
        ("Serif Bold", 1, true),
        ("Mono", 2, false),
        ("Mono Bold", 2, true),
    ] {
        if let Some(list) = fonts.families.get(&family(face, bold)).cloned() {
            fonts.families.insert(FontFamily::Name(alias.into()), list);
        }
    }
    // La familia proporcional del sistema usa Liberation Sans como base.
    if let Some(list) = fonts.families.get(&FontFamily::Name("Liberation Sans".into())).cloned() {
        fonts.families.insert(FontFamily::Proportional, list);
    }
}

#[test]
fn fuentes_conocidas_y_aproximadas() {
    assert_eq!(FACES.len(), 72);
    assert_eq!(canonical("Calibri"), "Carlito");
    assert_eq!(canonical("Cambria"), "Caladea");
    assert_eq!(canonical("Georgia"), "Gelasio");
    assert_eq!(canonical("Comic Sans MS"), "Comic Neue");
    assert_eq!(find("Liberation Serif,serif"), 1);
    assert_eq!(find("Arial"), 0);
    assert_eq!(find("Courier New"), 2);
    assert_eq!(canonical("Lato"), "Lato");
    assert_eq!(canonical("desconocida"), "");
    assert_eq!(face(find("IBM Plex Mono")).name, "IBM Plex Mono");
}
