use anyhow::Result;
use resvg::usvg;

static FONT: &[u8] = include_bytes!("../assets/fonts/DejaVuSans.ttf");

/// Renders all SVG text in the bundled font, whatever family it asks for, so
/// output does not depend on the fonts installed on the machine. (Without a
/// resolver, `usvg` leaves text out.)
struct BundledFont;

impl usvg::FontResolver for BundledFont {
    fn select_font(&self, _: &usvg::Font) -> Option<usvg::FontKey> {
        Some(usvg::FontKey(0))
    }

    fn select_fallback(&self, _: char, _: &usvg::Font, _: &[usvg::FontKey]) -> Option<usvg::FontKey> {
        None
    }

    fn load(&self, _: usvg::FontKey) -> Option<usvg::FontData> {
        Some(usvg::FontData::new(FONT, 0))
    }
}

/// Rasterizes an SVG string to a PNG byte buffer.
///
/// Scales the SVG to fit within `max_width` pixels (preserving aspect ratio),
/// capping at the original size. Returns `(png_bytes, width, height)`.
pub fn rasterize_svg_to_png(svg: &str, max_width: u32) -> Result<(Vec<u8>, u32, u32)> {
    let resolvers = usvg::Resolvers {
        font: &BundledFont,
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &resolvers)?;
    let size = tree.size();
    let scale = (max_width as f32 / size.width()).min(1.0);
    let w = (size.width() * scale).ceil() as u32;
    let h = (size.height() * scale).ceil() as u32;
    let mut pixmap = tiny_skia::Pixmap::new(w.max(1), h.max(1))
        .ok_or_else(|| anyhow::anyhow!("pixmap allocation failed ({}x{})", w, h))?;

    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let png = pixmap.encode_png()?;
    Ok((png, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Number of pixels that are not fully transparent.
    fn inked(svg: &str) -> usize {
        let (png, _, _) = rasterize_svg_to_png(svg, 400).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        img.pixels().filter(|p| p[3] > 0).count()
    }

    #[test]
    fn text_is_drawn_for_any_font_family() {
        for family in ["DejaVu Sans", "Arial", "sans-serif", "No Such Font"] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="40"><text x="5" y="28" font-size="20" font-family="{family}">Hello</text></svg>"#
            );
            assert!(inked(&svg) > 100, "no text drawn for {family}");
        }
    }
}
