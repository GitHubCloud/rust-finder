//! Renders the app icon (a blue rounded square with a folder) into an
//! iconset directory, ready for `iconutil -c icns`.
//!
//! Usage: cargo run -p explorer-platform --example make_icon -- <out.iconset>

use image::{Rgb, Rgba, RgbaImage};

/// Signed distance to a rounded rectangle (negative inside), in px.
fn sd_round_rect(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (x - cx).abs() - hw + r;
    let qy = (y - cy).abs() - hh + r;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Colour at (x, y) in a `size`×`size` canvas, or None for transparent.
fn shade(x: f32, y: f32, size: f32) -> Option<Rgb<u8>> {
    let s = size / 1024.0;
    let (x, y) = (x / s, y / s);
    // Background: rounded square with a vertical blue gradient.
    let bg = sd_round_rect(x, y, 512.0, 512.0, 470.0, 470.0, 190.0);
    if bg > 0.0 {
        return None;
    }
    let t = y / 1024.0;
    let mut r = lerp(28.0, 5.0, t);
    let mut g = lerp(140.0, 95.0, t);
    let mut b = lerp(255.0, 230.0, t);
    // Folder back (with tab): slightly darker.
    let back = sd_round_rect(x, y, 512.0, 560.0, 270.0, 180.0, 50.0);
    let tab = sd_round_rect(x, y, 380.0, 370.0, 140.0, 60.0, 40.0);
    if back.min(tab) < 0.0 {
        r *= 0.82;
        g *= 0.82;
        b *= 0.85;
    }
    // Folder front: lighter, rounded, with a soft highlight line on top.
    let front = sd_round_rect(x, y, 512.0, 600.0, 270.0, 150.0, 50.0);
    if front < 0.0 {
        let ft = ((y - 450.0) / 300.0).clamp(0.0, 1.0);
        r = lerp(250.0, 205.0, ft);
        g = lerp(252.0, 225.0, ft);
        b = lerp(255.0, 250.0, ft);
        if front > -14.0 {
            r = 255.0;
            g = 255.0;
            b = 255.0;
        }
    }
    Some(Rgb([
        (r).clamp(0.0, 255.0) as u8,
        (g).clamp(0.0, 255.0) as u8,
        (b).clamp(0.0, 255.0) as u8,
    ]))
}

fn render(size: u32) -> RgbaImage {
    // Supersample 2x for smooth edges.
    let ss = 2;
    let big = size * ss;
    let mut img = RgbaImage::new(big, big);
    for y in 0..big {
        for x in 0..big {
            let px = shade(x as f32 + 0.5, y as f32 + 0.5, big as f32);
            img.put_pixel(
                x,
                y,
                match px {
                    Some(c) => Rgba([c[0], c[1], c[2], 255]),
                    None => Rgba([0, 0, 0, 0]),
                },
            );
        }
    }
    image::imageops::resize(&img, size, size, image::imageops::FilterType::Lanczos3)
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .expect("usage: make_icon <out.iconset>");
    std::fs::create_dir_all(&out).expect("create iconset dir");
    for (name, size) in [
        ("icon_16x16", 16u32),
        ("icon_16x16@2x", 32),
        ("icon_32x32", 32),
        ("icon_32x32@2x", 64),
        ("icon_128x128", 128),
        ("icon_128x128@2x", 256),
        ("icon_256x256", 256),
        ("icon_256x256@2x", 512),
        ("icon_512x512", 512),
        ("icon_512x512@2x", 1024),
    ] {
        let path = format!("{out}/{name}.png");
        render(size).save(&path).expect("write png");
        println!("wrote {path}");
    }
}
