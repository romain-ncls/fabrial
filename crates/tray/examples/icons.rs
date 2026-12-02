//! Draws every look of the tray icon on a dark and a light panel into one
//! PNG: the large drawing at 96 px, then the small one (16 px) enlarged
//! four times with its pixels kept square, then at its real size:
//! `cargo run -p fabrial-tray --example icons -- <out.png>`.

use anyhow::{Context, Result};
use fabrial_tray::icon::{self, all_looks};
use resvg::tiny_skia::{Color, FilterQuality, Paint, Pixmap, PixmapPaint, Rect, Transform};

fn main() -> Result<()> {
    let out = std::env::args().nth(1).context("usage: icons <out.png>")?;
    let looks = all_looks();
    let (small, big, zoom, pad) = (16u32, 96u32, 4u32, 16u32);
    let cell = big + 2 * pad;
    let width = cell * looks.len() as u32;
    let row = big + small * zoom + small + 4 * pad;
    let mut sheet = Pixmap::new(width, 2 * row).context("the sheet")?;
    let plain = PixmapPaint::default();
    let square = PixmapPaint {
        quality: FilterQuality::Nearest,
        ..PixmapPaint::default()
    };
    for (r, bg) in [
        Color::from_rgba8(0x1B, 0x1F, 0x27, 0xFF),
        Color::from_rgba8(0xE9, 0xEC, 0xF2, 0xFF),
    ]
    .into_iter()
    .enumerate()
    {
        let mut paint = Paint::default();
        paint.set_color(bg);
        let rect = Rect::from_xywh(0., (r as u32 * row) as f32, width as f32, row as f32).unwrap();
        sheet.fill_rect(rect, &paint, Transform::identity(), None);
        for (i, look) in looks.iter().enumerate() {
            let x = i as u32 * cell + pad;
            let mut y = r as u32 * row + pad;
            let b = icon::pixmap(look, big)?;
            sheet.draw_pixmap(
                x as i32,
                y as i32,
                b.as_ref(),
                &plain,
                Transform::identity(),
                None,
            );
            y += big + pad;
            let s = icon::pixmap(look, small)?;
            let zx = x + (big - small * zoom) / 2;
            let t = Transform::from_scale(zoom as f32, zoom as f32);
            sheet.draw_pixmap(
                (zx / zoom) as i32,
                (y / zoom) as i32,
                s.as_ref(),
                &square,
                t,
                None,
            );
            y += small * zoom + pad;
            let sx = x + (big - small) / 2;
            sheet.draw_pixmap(
                sx as i32,
                y as i32,
                s.as_ref(),
                &plain,
                Transform::identity(),
                None,
            );
        }
    }
    sheet
        .save_png(&out)
        .with_context(|| format!("writing {out}"))?;
    println!("{out}: {} looks", looks.len());
    Ok(())
}
