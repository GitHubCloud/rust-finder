//! Builds a macOS `.iconset` from a single square source image.
//!
//! The source (drawn artwork) has a white background and a drop shadow. macOS
//! icons are rounded squares with transparency around them, so the tool
//! locates the artwork's rounded-square extent (the bounding box of saturated
//! pixels) and masks everything outside it to transparent — keeping the white
//! areas *inside* the artwork untouched.
//!
//! Usage: cargo run -p rust-finder-platform --example make_iconset -- <source.png> <out.iconset>

use image::{Rgba, RgbaImage};

/// Squircle corner radius as a fraction of the icon's side.
const CORNER_RATIO: f32 = 0.225;
/// Saturation above which a pixel counts as artwork (not background/shadow).
const SATURATION_THRESHOLD: f32 = 0.18;

fn is_artwork(p: &Rgba<u8>) -> bool {
    let (r, g, b) = (p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let sat = if max > 0.0 { (max - min) / max } else { 0.0 };
    sat > SATURATION_THRESHOLD
}

/// Bounding box of saturated pixels: (left, top, right, bottom).
fn artwork_bounds(img: &RgbaImage) -> (u32, u32, u32, u32) {
    let (mut l, mut t, mut r, mut b) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if is_artwork(p) {
            l = l.min(x);
            t = t.min(y);
            r = r.max(x);
            b = b.max(y);
        }
    }
    if l == u32::MAX {
        (0, 0, img.width() - 1, img.height() - 1)
    } else {
        (l, t, r, b)
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let source = args.next().expect("usage: make_iconset <source.png> <out.iconset>");
    let out = args.next().expect("usage: make_iconset <source.png> <out.iconset>");

    let img = image::open(&source).expect("read source image").to_rgba8();

    // If the artwork already has a transparent background (corners are
    // see-through), trust it as-is: no cropping, masking or padding needed.
    let (w0, h0) = img.dimensions();
    let corners = [
        img.get_pixel(0, 0)[3],
        img.get_pixel(w0 - 1, 0)[3],
        img.get_pixel(0, h0 - 1)[3],
        img.get_pixel(w0 - 1, h0 - 1)[3],
    ];
    if corners.iter().all(|a| *a == 0) {
        println!("source has a transparent background: using it as-is");
        write_iconset(&img, &out);
        return;
    }

    let (l, t, r, b) = artwork_bounds(&img);
    println!("artwork bounds: {l},{t} - {r},{b}");

    // Square crop centred on the artwork, with a little breathing room so the
    // rounded corners are not clipped.
    let side = (r - l + 1).max(b - t + 1);
    let center_x = (l + r) as f32 / 2.0;
    let center_y = (t + b) as f32 / 2.0;
    let half = side as f32 / 2.0 + side as f32 * 0.01;
    let mut square = RgbaImage::new(side, side);
    for (x, y, p) in square.enumerate_pixels_mut() {
        let sx = (center_x - half + x as f32).round() as i64;
        let sy = (center_y - half + y as f32).round() as i64;
        *p = if sx >= 0
            && sy >= 0
            && (sx as u32) < img.width()
            && (sy as u32) < img.height()
        {
            *img.get_pixel(sx as u32, sy as u32)
        } else {
            Rgba([0, 0, 0, 0])
        };
    }

    // Apply the rounded-square mask (4×4 supersampled for smooth edges).
    let w = square.width() as f32;
    // Inset the mask slightly: the source artwork was drawn on white, so its
    // outermost pixels are blended with white and would show as a halo.
    let inset = w * 0.008;
    let radius = (w * CORNER_RATIO - inset).max(1.0);
    let half_extent = w / 2.0 - inset;
    let half_w = w / 2.0;
    for (x, y, p) in square.enumerate_pixels_mut() {
        let mut inside = 0u32;
        for sy in 0..4 {
            for sx in 0..4 {
                let px = x as f32 + (sx as f32 + 0.5) / 4.0;
                let py = y as f32 + (sy as f32 + 0.5) / 4.0;
                let qx = (px - half_w).abs() - (half_extent - radius);
                let qy = (py - half_w).abs() - (half_extent - radius);
                let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
                if outside + qx.max(qy).min(0.0) - radius <= 0.0 {
                    inside += 1;
                }
            }
        }
        let coverage = inside as f32 / 16.0;
        p[3] = (p[3] as f32 * coverage).round() as u8;
    }

    // macOS icons keep a margin around the artwork (the squircle covers
    // ~85% of the canvas); without it the icon looks oversized in the Dock.
    const PADDING: f32 = 0.075;
    let canvas = w as u32;
    let inner = (w * (1.0 - 2.0 * PADDING)).round().max(16.0) as u32;
    let scaled = image::imageops::resize(
        &square,
        inner,
        inner,
        image::imageops::FilterType::Lanczos3,
    );
    let mut padded = RgbaImage::new(canvas, canvas);
    let offset = (canvas - inner) / 2;
    image::imageops::overlay(&mut padded, &scaled, offset as i64, offset as i64);

    write_iconset(&padded, &out);
}

/// Resize `image` into every iconset entry.
fn write_iconset(image: &RgbaImage, out: &str) {
    std::fs::create_dir_all(out).expect("create iconset dir");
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
        let resized = image::imageops::resize(image, size, size, image::imageops::FilterType::Lanczos3);
        let path = format!("{out}/{name}.png");
        resized.save(&path).expect("write png");
        println!("wrote {path}");
    }
}
