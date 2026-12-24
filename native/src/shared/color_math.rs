pub fn parse(text: &str) -> Option<ColorValue> {
    let text = text.trim().trim_start_matches('#');
    if ![3, 6].contains(&text.len()) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let digits = if text.len() == 3 {
        text.chars().flat_map(|c| [c, c]).collect::<String>()
    } else {
        text.into()
    };
    let value = u32::from_str_radix(&digits, 16).ok()?;
    Some(rgb(
        ((value >> 16) & 255) as f32,
        ((value >> 8) & 255) as f32,
        (value & 255) as f32,
    ))
}
fn rgb(r: f32, g: f32, b: f32) -> ColorValue {
    let [r, g, b] = [r, g, b].map(|n| n.clamp(0.0, 255.0).round() as u8);
    let [rr, gg, bb] = [r, g, b].map(|n| f32::from(n) / 255.0);
    let maximum = rr.max(gg).max(bb);
    let minimum = rr.min(gg).min(bb);
    let d = maximum - minimum;
    let hue = if d == 0.0 {
        0.0
    } else {
        (if maximum == rr {
            (gg - bb) / d
        } else if maximum == gg {
            (bb - rr) / d + 2.0
        } else {
            (rr - gg) / d + 4.0
        } * 60.0)
            .rem_euclid(360.0)
    };
    hsv(
        hue,
        if maximum == 0.0 {
            0.0
        } else {
            d / maximum * 100.0
        },
        maximum * 100.0,
    )
}
#[allow(clippy::useless_conversion)] // Slint uses SharedString, GPUI uses String.
fn hsv(h: f32, s: f32, v: f32) -> ColorValue {
    let (h, s, v) = (
        h.rem_euclid(360.0),
        s.clamp(0.0, 100.0) / 100.0,
        v.clamp(0.0, 100.0) / 100.0,
    );
    let channel = |n: f32| {
        let k = (n + h / 60.0) % 6.0;
        (255.0 * (v - v * s * 0.0f32.max(k.min(4.0 - k).min(1.0)))).round() as u8
    };
    let (r, g, b) = (channel(5.0), channel(3.0), channel(1.0));
    let l = v * (1.0 - s / 2.0);
    let sl = if l == 0.0 || l == 1.0 {
        0.0
    } else {
        (v - l) / l.min(1.0 - l)
    };
    ColorValue {
        hex: format!("#{r:02x}{g:02x}{b:02x}").into(),
        digits: format!("{r:02x}{g:02x}{b:02x}").into(),
        color: color_from_rgb(r, g, b),
        hue: h,
        saturation: s * 100.0,
        brightness: v * 100.0,
        red: i32::from(r),
        green: i32::from(g),
        blue: i32::from(b),
        hsl_s: sl * 100.0,
        hsl_l: l * 100.0,
    }
}

fn channel(current: ColorValue, channel: &str, value: &str) -> ColorValue {
    let number = value.trim().parse::<f32>().ok().filter(|n| n.is_finite());
    let Some(number) = number else { return current };
    match channel {
        "R" => rgb(number, current.green as f32, current.blue as f32),
        "G" => rgb(current.red as f32, number, current.blue as f32),
        "B" => rgb(current.red as f32, current.green as f32, number),
        "H" | "S" | "L" => {
            let (h, s, l) = match channel {
                "H" => (number, current.hsl_s, current.hsl_l),
                "S" => (current.hue, number, current.hsl_l),
                _ => (current.hue, current.hsl_s, number),
            };
            let (s, l) = (s.clamp(0.0, 100.0) / 100.0, l.clamp(0.0, 100.0) / 100.0);
            let v = l + s * l.min(1.0 - l);
            hsv(
                h,
                if v == 0.0 {
                    0.0
                } else {
                    2.0 * (1.0 - l / v) * 100.0
                },
                v * 100.0,
            )
        }
        _ => current,
    }
}
