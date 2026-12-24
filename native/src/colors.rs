//! Colour conversions ported from ui/src/lib/color.ts.
use crate::{AppWindow, ColorTools, ColorValue};
use slint::{ComponentHandle, Model};

pub fn init(ui: &AppWindow) {
    let api = ui.global::<ColorTools>();
    api.on_parse(|text| parse(&text).unwrap_or_default());
    api.on_edit(|text| {
        if text.trim().trim_start_matches('#').len() == 6 {
            parse(&text).unwrap_or_default()
        } else {
            ColorValue::default()
        }
    });
    api.on_contains(|model, color| model.iter().any(|swatch| swatch.hex == color));
    api.on_hsv(hsv);
    api.on_channel(|current, name, value| channel(current, &name, &value));
}

fn color_from_rgb(r: u8, g: u8, b: u8) -> slint::Color {
    slint::Color::from_rgb_u8(r, g, b)
}

include!("shared/color_math.rs");

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn colour_math_matches_the_original_picker() {
        let c = parse("8686fe").unwrap();
        assert_eq!((c.red, c.green, c.blue), (134, 134, 254));
        assert!((c.hue - 240.0).abs() < 0.001);
        assert_eq!(parse("#abc").unwrap().hex, "#aabbcc");
        assert!(parse("red").is_none());
        for color in [
            "#000000", "#ffffff", "#ff0000", "#00ff00", "#0000ff", "#8686fe", "#f35e62", "#2091f7",
        ] {
            let c = parse(color).unwrap();
            assert_eq!(hsv(c.hue, c.saturation, c.brightness).hex, color);
        }
        let black = hsv(240.0, 98.0, 0.0);
        assert_eq!(black.hex, "#000000");
        assert_eq!(black.hue, 240.0);
        assert_eq!(black.saturation, 98.0);
    }
}
