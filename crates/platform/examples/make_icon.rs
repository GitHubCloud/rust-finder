//! Renders the Rust Finder app icon into an iconset directory, ready for
//! `iconutil -c icns`.
//!
//! The design borrows the two-tone blue squircle of Finder's icon and puts
//! Ferris (Rust's crab) behind a white folder: two claws on the sides and two
//! eyes peeking over the folder's top edge, plus a friendly smile on the
//! folder face.
//!
//! Usage: cargo run -p rust-finder-platform --example make_icon -- <out.iconset>

use image::{Rgb, Rgba, RgbaImage};

/// Signed distance to a rounded rectangle (negative inside), in px.
fn sd_round_rect(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (x - cx).abs() - hw + r;
    let qy = (y - cy).abs() - hh + r;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

fn sd_circle(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> f32 {
    ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn mix(a: Rgb<u8>, b: Rgb<u8>, t: f32) -> Rgb<u8> {
    let t = t.clamp(0.0, 1.0);
    Rgb([
        lerp(a.0[0] as f32, b.0[0] as f32, t) as u8,
        lerp(a.0[1] as f32, b.0[1] as f32, t) as u8,
        lerp(a.0[2] as f32, b.0[2] as f32, t) as u8,
    ])
}

const BG_TOP: Rgb<u8> = Rgb([0x6c, 0xd4, 0xff]);
const BG_BOTTOM: Rgb<u8> = Rgb([0x0a, 0x64, 0xdc]);
const FOLDER_FRONT: Rgb<u8> = Rgb([0xf7, 0xfb, 0xff]);
const FOLDER_FRONT_LOW: Rgb<u8> = Rgb([0xd9, 0xe8, 0xff]);
const FOLDER_BACK: Rgb<u8> = Rgb([0xa8, 0xcd, 0xf5]);
const FERRIS: Rgb<u8> = Rgb([0xf2, 0x4e, 0x1d]);
const FERRIS_DARK: Rgb<u8> = Rgb([0xc2, 0x33, 0x0d]);
const INK: Rgb<u8> = Rgb([0x1d, 0x1d, 0x1f]);

/// Colour at (x, y) on a 1024-unit canvas, or None for transparency.
fn shade(x: f32, y: f32) -> Option<Rgb<u8>> {
    // macOS squircle background.
    if sd_round_rect(x, y, 512.0, 512.0, 470.0, 470.0, 190.0) > 0.0 {
        return None;
    }
    let mut color = mix(BG_TOP, BG_BOTTOM, y / 1024.0);

    // --- Ferris behind the folder ------------------------------------------
    // Claws: rounded blobs with a wedge cut out, one per side.
    let claw_l = sd_circle(x, y, 238.0, 588.0, 104.0)
        .min(sd_circle(x, y, 182.0, 528.0, 62.0))
        .max(-sd_round_rect(x, y, 202.0, 662.0, 74.0, 48.0, 32.0));
    let claw_r = sd_circle(x, y, 786.0, 588.0, 104.0)
        .min(sd_circle(x, y, 842.0, 528.0, 62.0))
        .max(-sd_round_rect(x, y, 822.0, 662.0, 74.0, 48.0, 32.0));
    let claws = claw_l.min(claw_r);
    // Eye stalks (slightly curved: two overlapping rounded rects).
    let stalk_l = sd_round_rect(x, y, 402.0, 380.0, 26.0, 82.0, 26.0);
    let stalk_r = sd_round_rect(x, y, 622.0, 380.0, 26.0, 82.0, 26.0);
    // Eyes.
    let eye_l = sd_circle(x, y, 402.0, 300.0, 66.0);
    let eye_r = sd_circle(x, y, 622.0, 300.0, 66.0);
    let ferris = claws.min(stalk_l).min(stalk_r).min(eye_l).min(eye_r);
    if ferris < 0.0 {
        color = mix(color, FERRIS, 1.0);
        // A darker rim where the crab meets the background.
        if ferris > -16.0 && (claws < 0.0 || stalk_l < 0.0 || stalk_r < 0.0) {
            color = mix(color, FERRIS_DARK, 0.75);
        }
    }
    // Pupils sit on the eyes, above everything on the crab.
    let pupil_l = sd_circle(x, y, 412.0, 306.0, 30.0);
    let pupil_r = sd_circle(x, y, 632.0, 306.0, 30.0);
    if pupil_l < 0.0 || pupil_r < 0.0 {
        color = INK;
    }
    // Eye highlights.
    let shine_l = sd_circle(x, y, 400.0, 292.0, 10.0);
    let shine_r = sd_circle(x, y, 620.0, 292.0, 10.0);
    if (shine_l < 0.0 || shine_r < 0.0) && ferris < 0.0 {
        color = Rgb([0xff, 0xff, 0xff]);
    }

    // --- Folder ------------------------------------------------------------
    // Back panel with a tab.
    let back = sd_round_rect(x, y, 512.0, 610.0, 330.0, 210.0, 58.0);
    let tab = sd_round_rect(x, y, 360.0, 424.0, 170.0, 62.0, 44.0);
    if back.min(tab) < 0.0 {
        color = if back.min(tab) > -10.0 {
            mix(FOLDER_BACK, FOLDER_FRONT, 0.35)
        } else {
            FOLDER_BACK
        };
    }
    // Front panel: rounded, with a vertical sheen.
    let front = sd_round_rect(x, y, 512.0, 660.0, 340.0, 200.0, 62.0);
    if front < 0.0 {
        color = mix(
            FOLDER_FRONT,
            FOLDER_FRONT_LOW,
            ((y - 500.0) / 380.0).clamp(0.0, 1.0),
        );
        if front > -8.0 {
            color = Rgb([0xff, 0xff, 0xff]);
        }
    }
    // Finder-style smile: an arc of a circle, only its lower half.
    let smile_center_y = 664.0;
    let radius = ((x - 512.0).powi(2) + (y - smile_center_y).powi(2)).sqrt();
    let on_arc = (radius - 168.0).abs() < 9.0;
    let lower_half = y > smile_center_y + 20.0 && (x - 512.0).abs() < 132.0;
    if front < -24.0 && on_arc && lower_half {
        color = mix(FOLDER_FRONT_LOW, BG_BOTTOM, 0.6);
    }
    Some(color)
}

fn render(size: u32) -> RgbaImage {
    // Supersample 2x for smooth edges.
    let ss = 2;
    let big = size * ss;
    let mut img = RgbaImage::new(big, big);
    for y in 0..big {
        for x in 0..big {
            let p = shade(
                (x as f32 + 0.5) * 1024.0 / big as f32,
                (y as f32 + 0.5) * 1024.0 / big as f32,
            );
            img.put_pixel(
                x,
                y,
                match p {
                    Some(c) => Rgba([c.0[0], c.0[1], c.0[2], 255]),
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
