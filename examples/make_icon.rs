//! Generates Larp's black-and-white icons from the colour logo.
//!
//!     cargo run --example make_icon
//!
//! Input:  assets/logo-source.webp (gold logo on black)
//! Output: assets/logo-white.png   white logo, transparent background (dark UI)
//!         assets/logo-white-64.png  small copy for the toolbar
//!         assets/logo-black.png   black logo, transparent background (light UI)
//!         assets/icon.ico         app icon: white logo with a black outline,
//!                                 readable on both light and dark taskbars
//!         assets/icon-64.rgba     same, raw 64x64 RGBA for the window icon

use image::{imageops, ImageBuffer, Rgba, RgbaImage};

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn main() {
    let src = image::open("assets/logo-source.webp").expect("assets/logo-source.webp").to_rgba8();
    let (w, h) = src.dimensions();

    // Brightness -> shape. The black background (and the black inside of the
    // banknotes) becomes transparent, the gold lines become the logo.
    let mut alpha = vec![0f32; (w * h) as usize];
    let mut shade = vec![0f32; (w * h) as usize];
    for (x, y, p) in src.enumerate_pixels() {
        let l = (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / 255.0;
        let i = (y * w + x) as usize;
        alpha[i] = smoothstep(0.22, 0.46, l);
        // Keep a little of the metal shading, but mostly flat.
        shade[i] = (0.78 + 0.22 * smoothstep(0.25, 0.85, l)).min(1.0);
    }

    // Crop to the logo with some padding, as a square.
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if alpha[(y * w + x) as usize] > 0.05 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    let side = (x1 - x0).max(y1 - y0);
    let pad = side / 14;
    let full = side + 2 * pad;
    let cx = (x0 + x1) / 2;
    let cy = (y0 + y1) / 2;
    let ox = cx as i64 - full as i64 / 2;
    let oy = cy as i64 - full as i64 / 2;

    let sample = |buf: &Vec<f32>, x: u32, y: u32| -> f32 {
        let sx = ox + x as i64;
        let sy = oy + y as i64;
        if sx < 0 || sy < 0 || sx >= w as i64 || sy >= h as i64 {
            0.0
        } else {
            buf[(sy as u32 * w + sx as u32) as usize]
        }
    };

    let make = |white: bool| -> RgbaImage {
        ImageBuffer::from_fn(full, full, |x, y| {
            let a = sample(&alpha, x, y);
            let s = sample(&shade, x, y);
            let v = if white { (255.0 * s) as u8 } else { (255.0 * (1.0 - s) * 0.6) as u8 };
            Rgba([v, v, v, (255.0 * a) as u8])
        })
    };
    let white = make(true);
    let black = make(false);

    // App icon: black outline (alpha grown outwards) under the white logo.
    let radius = (full as f32 * 0.017).max(2.0) as i64;
    let mut outline = vec![0f32; (full * full) as usize];
    let base: Vec<f32> = (0..full * full).map(|i| sample(&alpha, i % full, i / full)).collect();
    // Separable max filter (square), cheap enough at this size.
    let mut tmp = vec![0f32; (full * full) as usize];
    for y in 0..full as i64 {
        for x in 0..full as i64 {
            let mut m = 0f32;
            for d in -radius..=radius {
                let xx = x + d;
                if xx >= 0 && xx < full as i64 {
                    m = m.max(base[(y * full as i64 + xx) as usize]);
                }
            }
            tmp[(y * full as i64 + x) as usize] = m;
        }
    }
    for y in 0..full as i64 {
        for x in 0..full as i64 {
            let mut m = 0f32;
            for d in -radius..=radius {
                let yy = y + d;
                if yy >= 0 && yy < full as i64 {
                    m = m.max(tmp[(yy * full as i64 + x) as usize]);
                }
            }
            outline[(y * full as i64 + x) as usize] = m;
        }
    }
    let app: RgbaImage = ImageBuffer::from_fn(full, full, |x, y| {
        let i = (y * full + x) as usize;
        let a_logo = base[i];
        let a_out = outline[i];
        // white logo over black outline
        let v = (255.0 * white.get_pixel(x, y)[0] as f32 / 255.0 * a_logo) as u8;
        let a = a_logo + a_out * (1.0 - a_logo);
        let v = if a > 0.0 { (v as f32 / a).min(255.0) as u8 } else { 0 };
        Rgba([v, v, v, (255.0 * a) as u8])
    });

    let resize = |img: &RgbaImage, s: u32| imageops::resize(img, s, s, imageops::FilterType::Lanczos3);
    resize(&white, 512).save("assets/logo-white.png").unwrap();
    resize(&white, 64).save("assets/logo-white-64.png").unwrap(); // toolbar
    resize(&black, 512).save("assets/logo-black.png").unwrap();

    // Multi-size .ico for the .exe and taskbar.
    let file = std::fs::File::create("assets/icon.ico").unwrap();
    let frames: Vec<image::codecs::ico::IcoFrame> = [16u32, 24, 32, 48, 64, 128, 256]
        .iter()
        .map(|&s| {
            let img = resize(&app, s);
            image::codecs::ico::IcoFrame::as_png(img.as_raw(), s, s, image::ExtendedColorType::Rgba8).unwrap()
        })
        .collect();
    image::codecs::ico::IcoEncoder::new(file).encode_images(&frames).unwrap();

    std::fs::write("assets/icon-64.rgba", resize(&app, 64).as_raw()).unwrap();
    resize(&app, 256).save("assets/icon-preview.png").unwrap();
    println!("icons written to assets/ (logo {full}x{full}, outline {radius}px)");
}
