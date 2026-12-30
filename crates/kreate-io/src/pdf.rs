//! PDF write of a drawing: vector lines on a page of a given size, for
//! printing and for sending to whoever makes the part. See
//! design/2d-drafting.md §9.
//!
//! One page, its contents one stream. The drawing's metres are the page's
//! (a sheet from [`crate::sheet`] is drawn a millimetre to a millimetre).
//! Each curve is stroked in its layer's or its own colour, weight and
//! linetype; text is drawn as the outlines of its letters in the program's
//! own font, Pretendard, filled — so Hangul reads as it does on screen,
//! with no font for the reader to find, and the page looks the same in
//! every viewer. Dimensions are drawn out as the DXF writer draws them.

use std::fmt::Write as _;
use std::io::Write as _;

use kreate_geom2d::DVec2;
use kreate_scene::drawing::Drawing;

use crate::plot::{letters, marks, Mark};

/// Points to a metre: 72 a 25.4 mm inch.
const PT: f64 = 72.0 / 0.0254;

/// The drawing as a one-page PDF, `width` by `height` metres, the
/// drawing's origin at the page's bottom left.
pub fn write(drawing: &Drawing, width: f64, height: f64) -> Vec<u8> {
    write_pages(&[(drawing, width, height)])
}

/// Multiple drawing sheets combined into a single multi-page PDF 1.4 file.
/// Each entry is `(drawing, width_m, height_m)`.
pub fn write_pages(pages: &[(&Drawing, f64, f64)]) -> Vec<u8> {
    let rendered: Vec<(String, f64, f64)> = pages
        .iter()
        .map(|&(d, w, h)| (render_page(d), w * PT, h * PT))
        .collect();
    document_pages(&rendered)
}

fn render_page(drawing: &Drawing) -> String {
    let mut page = String::new();
    // Round caps and joins, as a plotter's pen draws.
    page.push_str("1 J 1 j\n");
    for mark in marks(drawing) {
        match mark {
            Mark::Stroke {
                points,
                closed,
                ink,
            } => {
                let _ = writeln!(page, "{} RG", rgb(ink.colour));
                let _ = writeln!(page, "{} w", num(ink.width * PT));
                let dashes: Vec<String> = ink.dashes.iter().map(|v| num(v * PT)).collect();
                let _ = writeln!(page, "[{}] 0 d", dashes.join(" "));
                path(&mut page, &points);
                page.push_str(if closed { " h S\n" } else { " S\n" });
            }
            Mark::Words { text, colour } => {
                let contours = letters(&text);
                if contours.is_empty() {
                    continue;
                }
                let _ = writeln!(page, "{} rg", rgb(colour));
                for c in &contours {
                    path(&mut page, c);
                    page.push_str(" h\n");
                }
                page.push_str("f\n");
            }
        }
    }
    page
}

/// From the first point to the last.
fn path(page: &mut String, points: &[DVec2]) {
    for (i, p) in points.iter().enumerate() {
        let sep = if i == 0 { "" } else { " " };
        let to = if i == 0 { "m" } else { "l" };
        let _ = write!(page, "{sep}{} {} {to}", x(p), y(p));
    }
}

fn x(p: &DVec2) -> String {
    num(p.x * PT)
}

fn y(p: &DVec2) -> String {
    num(p.y * PT)
}

fn num(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() {
        "0".into()
    } else {
        s.into()
    }
}

/// A colour, each part from 0 to 1.
fn rgb(c: [u8; 3]) -> String {
    c.map(|c| num(f64::from(c) / 255.0)).join(" ")
}

/// The file: catalog, pages, each page and its compressed contents, info, and
/// the cross-reference table that finds them.
fn document_pages(pages: &[(String, f64, f64)]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets = Vec::new();
    let mut object = |out: &mut Vec<u8>, body: &[u8]| -> usize {
        offsets.push(out.len());
        let n = offsets.len();
        out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
        n
    };
    // Object 1: Catalog
    object(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>");
    // Object 2: Pages (page objects sit at 3, 5, 7, ...; streams at 4, 6, 8, ...)
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", 3 + i * 2))
        .collect();
    object(
        &mut out,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            pages.len()
        )
        .as_bytes(),
    );
    for (i, (content, width_pt, height_pt)) in pages.iter().enumerate() {
        let stream_obj_id = 4 + i * 2;
        object(
            &mut out,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Contents {} 0 R /Resources << >> >>",
                num(*width_pt),
                num(*height_pt),
                stream_obj_id
            )
            .as_bytes(),
        );
        let mut deflate =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = deflate.write_all(content.as_bytes());
        let stream = deflate.finish().unwrap_or_default();
        let mut body = format!(
            "<< /Length {} /Filter /FlateDecode >>\nstream\n",
            stream.len()
        )
        .into_bytes();
        body.extend_from_slice(&stream);
        body.extend_from_slice(b"\nendstream");
        object(&mut out, &body);
    }
    let info_id = object(&mut out, b"<< /Producer (Kreate) >>");
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes(),
    );
    for o in &offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R /Info {} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len() + 1,
            info_id
        )
        .as_bytes(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kreate_geom2d::Curve2D;
    use kreate_scene::drawing::{EntityKind, Text, TextAlign};
    use std::io::Read as _;

    fn contents(pdf: &[u8]) -> String {
        let start = pdf
            .windows(7)
            .position(|w| w == b"stream\n")
            .expect("a stream")
            + 7;
        let end = pdf
            .windows(10)
            .rposition(|w| w == b"\nendstream")
            .expect("its end");
        let mut text = String::new();
        flate2::read::ZlibDecoder::new(&pdf[start..end])
            .read_to_string(&mut text)
            .expect("inflates");
        text
    }

    /// A page the size asked, its table pointing at each object, lines in
    /// points, a dashed layer dashed, and text — Hangul too — drawn as
    /// filled outlines.
    #[test]
    fn a_drawing_is_a_page_of_strokes_and_filled_letters() {
        let mut d = Drawing::new();
        let dashed = d.add_layer("HIDDEN");
        if let Some(l) = d.layers.iter_mut().find(|l| l.id == dashed) {
            l.linetype = "DASHED".into();
        }
        d.add_curve(Curve2D::Line {
            a: DVec2::new(0.01, 0.01),
            b: DVec2::new(0.1, 0.01),
        });
        d.current_layer = dashed;
        d.add_curve(Curve2D::Circle {
            c: DVec2::new(0.05, 0.05),
            r: 0.01,
        });
        d.add(EntityKind::Text(Text {
            at: DVec2::new(0.02, 0.08),
            height: 0.005,
            rotation: 0.0,
            content: "도면 A".into(),
            align: TextAlign::Left,
            font: String::new(),
        }));
        let pdf = write(&d, 0.297, 0.21);
        assert!(pdf.starts_with(b"%PDF-1.4"));
        let text = String::from_utf8_lossy(&pdf);
        assert!(
            text.contains("/MediaBox [0 0 841.89 595.276]"),
            "A4 landscape in points"
        );
        // Each object where the table says.
        let xref = text.rfind("xref\n").unwrap();
        let table = &text[xref..];
        for (i, line) in table.lines().skip(3).take(5).enumerate() {
            let at: usize = line[..10].parse().unwrap();
            assert!(
                text[at..].starts_with(&format!("{} 0 obj", i + 1)),
                "object {}",
                i + 1
            );
        }
        let page = contents(&pdf);
        // 10 mm is 28.346 pt.
        assert!(
            page.contains("28.346 28.346 m 283.465 28.346 l S"),
            "{page}"
        );
        assert!(page.contains("] 0 d"), "the circle is dashed");
        assert!(page.matches(" h\nf\n").count() >= 1, "letters are filled");
        assert!(
            page.matches(" h\n").count() > 4,
            "each letter's outlines: {page}"
        );
    }

    #[test]
    fn multi_page_pdf_contains_all_pages_and_valid_xref() {
        let mut p1 = Drawing::new();
        p1.add_curve(Curve2D::Line {
            a: DVec2::new(0.01, 0.01),
            b: DVec2::new(0.05, 0.01),
        });
        let mut p2 = Drawing::new();
        p2.add_curve(Curve2D::Circle {
            c: DVec2::new(0.1, 0.1),
            r: 0.02,
        });
        let pdf = write_pages(&[(&p1, 0.297, 0.21), (&p2, 0.42, 0.297)]);
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/Kids [3 0 R 5 0 R] /Count 2"));
        let xref = text.rfind("xref\n").unwrap();
        let table = &text[xref..];
        for (i, line) in table.lines().skip(3).take(7).enumerate() {
            let at: usize = line[..10].parse().unwrap();
            assert!(
                text[at..].starts_with(&format!("{} 0 obj", i + 1)),
                "object {}",
                i + 1
            );
        }
    }
}
