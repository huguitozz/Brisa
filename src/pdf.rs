//! Exportación de texto plano en A4 con Helvetica estándar y WinAnsi.
use anyhow::{Result, ensure};
use std::io::Write;

const LINES: usize = 45;
const MAX_WIDTH: usize = 475_000 / 11; // 475 puntos a 11 pt, en milésimas de em.

fn winansi(c: char) -> u8 {
    match c {
        ' '..='~' | '\u{a0}'..='ÿ' => c as u8,
        _ => "€�‚ƒ„…†‡ˆ‰Š‹Œ�Ž��‘’“”•–—˜™š›œ�žŸ"
            .chars()
            .position(|x| x == c && x != '�')
            .map_or(b'?', |i| 128 + i as u8),
    }
}

fn width(c: u8) -> usize {
    const ASCII: [usize; 95] = [
        278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556,
        556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722,
        722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722,
        667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556,
        556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500,
        500, 334, 260, 334, 584,
    ];
    match c {
        32..=126 => ASCII[(c - 32) as usize],
        160..=161 | 204..=207 | 236..=239 => 278,
        192..=197 | 200..=203 | 221 => 667,
        199 | 209 | 217..=220 => 722,
        210..=214 => 778,
        128 | 171 | 187 | 191 | 224..=229 | 231..=235 | 241..=246 | 249..=252 => 556,
        _ => 1015, // Estimación conservadora para los demás glifos.
    }
}

fn wrap(mut input: &[u8], lines: &mut Vec<Vec<u8>>) {
    loop {
        let mut used = 0;
        let mut space = None;
        let mut end = input.len();
        for (i, &byte) in input.iter().enumerate() {
            if byte == b' ' && i > 0 {
                space = Some(i);
            }
            used += width(byte);
            if used > MAX_WIDTH {
                end = space.unwrap_or(i);
                break;
            }
        }
        lines.push(input[..end].to_vec());
        if end == input.len() {
            break;
        }
        input = &input[end..];
        if input.starts_with(b" ") {
            input = &input[1..];
        }
        if input.is_empty() {
            break;
        }
    }
}

fn object(pdf: &mut Vec<u8>, offsets: &mut Vec<usize>) -> Result<()> {
    offsets.push(pdf.len());
    writeln!(pdf, "{} 0 obj", offsets.len())?;
    Ok(())
}

pub fn export(text: &str) -> Result<Vec<u8>> {
    ensure!(
        text.len() <= 16_000_000,
        "Texto demasiado extenso para PDF."
    );
    let mut lines = Vec::new();
    for line in text.replace("\r\n", "\n").replace('\r', "\n").lines() {
        let bytes: Vec<_> = line.replace('\t', "    ").chars().map(winansi).collect();
        wrap(&bytes, &mut lines);
        ensure!(
            lines.len() <= LINES * 5000,
            "El PDF supera las 5000 páginas."
        );
    }
    if lines.is_empty() {
        lines.push(Vec::new());
    }
    let count = lines.len().div_ceil(LINES);
    let mut pdf = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    object(&mut pdf, &mut offsets)?;
    writeln!(pdf, "<< /Type /Catalog /Pages 2 0 R >>\nendobj")?;
    object(&mut pdf, &mut offsets)?;
    write!(pdf, "<< /Type /Pages /Count {count} /Kids [")?;
    for n in 0..count {
        write!(pdf, "{} 0 R ", 4 + 2 * n)?;
    }
    writeln!(pdf, "] >>\nendobj")?;
    object(&mut pdf, &mut offsets)?;
    writeln!(
        pdf,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>\nendobj"
    )?;
    for (n, page) in lines.chunks(LINES).enumerate() {
        object(&mut pdf, &mut offsets)?;
        writeln!(
            pdf,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>\nendobj",
            5 + 2 * n
        )?;
        let mut stream = b"BT /F1 11 Tf 16 TL 60 774 Td\n".to_vec();
        for line in page {
            stream.push(b'(');
            for &byte in line {
                if matches!(byte, b'(' | b')' | b'\\') {
                    stream.push(b'\\');
                }
                stream.push(byte);
            }
            stream.extend_from_slice(b") Tj T*\n");
        }
        writeln!(
            stream,
            "ET\nBT /F1 9 Tf 0.4 g 458 36 Td (P\\341gina {} de {count}) Tj ET",
            n + 1
        )?;
        object(&mut pdf, &mut offsets)?;
        writeln!(pdf, "<< /Length {} >>\nstream", stream.len())?;
        pdf.extend_from_slice(&stream);
        writeln!(pdf, "endstream\nendobj")?;
    }
    let xref = pdf.len();
    let size = offsets.len() + 1;
    writeln!(pdf, "xref\n0 {size}\n0000000000 65535 f ")?;
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ")?;
    }
    writeln!(
        pdf,
        "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
    )?;
    Ok(pdf)
}

#[test]
fn exportacion_paginada() -> Result<()> {
    let pdf = export(&"España (sí) \\ 5 €\n".repeat(LINES + 1))?;
    assert!(pdf.windows(8).any(|s| s == b"/Count 2"));
    let sample = b"Espa\xf1a \\(s\xed\\) \\\\ 5 \x80";
    assert!(pdf.windows(sample.len()).any(|s| s == sample));
    let mut lines = vec![];
    wrap(&[b'W'; 200], &mut lines);
    assert_eq!(lines.concat(), vec![b'W'; 200]);
    assert!(lines.iter().all(|l| l.len() * width(b'W') <= MAX_WIDTH));
    Ok(())
}
