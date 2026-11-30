//! File icons from AppKit's `NSWorkspace`, rendered into an RGBA buffer.

use std::path::Path;

use objc2::AnyThread;
use objc2_app_kit::{
    NSBitmapImageRep, NSColor, NSColorSpace, NSDeviceRGBColorSpace, NSGraphicsContext, NSImage,
    NSWorkspace,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use crate::Icon;

/// Render the system icon for `path` (folder, app bundle, or document by
/// extension) into a `size × size` premultiplied RGBA8 bitmap.
///
/// Safe to call from any thread. Returns `None` if AppKit refuses.
pub fn icon_for_path(path: &Path, size: u32) -> Option<Icon> {
    if size == 0 || size > 1024 {
        return None;
    }
    let path_string = NSString::from_str(&path.to_string_lossy());
    let image = NSWorkspace::sharedWorkspace().iconForFile(&path_string);
    render(&image, size)
}

fn render(image: &NSImage, size: u32) -> Option<Icon> {
    let px = size as f64;
    let mut rgba = vec![0u8; (size as usize) * (size as usize) * 4];
    // Hand our buffer to the bitmap rep so AppKit draws straight into it.
    let mut plane = rgba.as_mut_ptr();
    unsafe {
        let rep = NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            &mut plane,
            size as isize,
            size as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            (size * 4) as isize,
            32,
        )?;
        let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&context));
        image.drawInRect(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(px, px)));
        NSGraphicsContext::restoreGraphicsState_class();
    }
    Some(Icon { size, rgba })
}

/// The system accent colour (what Finder highlights with), as sRGB bytes.
pub fn accent_color() -> Option<(u8, u8, u8)> {
    let color = NSColor::controlAccentColor();
    let space = NSColorSpace::sRGBColorSpace();
    let color = color.colorUsingColorSpace(&space)?;
    let component = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Some((
        component(color.redComponent()),
        component(color.greenComponent()),
        component(color.blueComponent()),
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn accent_color_is_in_range() {
        let (r, g, b) = super::accent_color().expect("accent");
        // macOS ships only saturated accents; blue is the default.
        assert!(
            r > 0 || g > 0 || b > 0,
            "accent should not be black: {r},{g},{b}"
        );
    }

    use super::*;

    #[test]
    fn renders_folder_icon_with_transparent_corners() {
        let icon = icon_for_path(Path::new("/"), 32).expect("icon");
        assert_eq!(icon.size, 32);
        assert_eq!(icon.rgba.len(), 32 * 32 * 4);
        // macOS icons are rounded squares: the corner is transparent, the
        // centre is not.
        assert_eq!(&icon.rgba[..4], &[0, 0, 0, 0]);
        let centre = (16 * 32 + 16) * 4;
        assert!(icon.rgba[centre + 3] > 0, "centre pixel should be opaque");
    }

    #[test]
    fn rejects_absurd_sizes() {
        assert!(icon_for_path(Path::new("/"), 0).is_none());
        assert!(icon_for_path(Path::new("/"), 4096).is_none());
    }
}
