//! Renders assets/jarvis.svg into assets/jarvis.ico and assets/jarvis-256.png.

use std::path::PathBuf;

fn render(tree: &resvg::usvg::Tree, size: u32) -> resvg::tiny_skia::Pixmap {
    let mut pix = resvg::tiny_skia::Pixmap::new(size, size).expect("pixmap");
    let scale = size as f32 / tree.size().width();
    resvg::render(tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pix.as_mut());
    pix
}

fn main() {
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let svg = std::fs::read(assets.join("jarvis.svg")).expect("read svg");
    let tree = resvg::usvg::Tree::from_data(&svg, &resvg::usvg::Options::default()).expect("parse svg");

    let mut dir = ico::IconDir::new(ico::ResourceType::Icon);
    for size in [16u32, 20, 24, 32, 40, 48, 64, 128, 256] {
        let pix = render(&tree, size);
        // tiny-skia stores premultiplied RGBA; ICO wants straight alpha.
        let rgba: Vec<u8> = pix.pixels().iter().flat_map(|p| { let c = p.demultiply(); [c.red(), c.green(), c.blue(), c.alpha()] }).collect();
        let img = ico::IconImage::from_rgba_data(size, size, rgba);
        dir.add_entry(ico::IconDirEntry::encode(&img).expect("encode"));
        if size == 256 {
            pix.save_png(assets.join("jarvis-256.png")).expect("png");
        }
    }
    let f = std::fs::File::create(assets.join("jarvis.ico")).expect("ico file");
    dir.write(f).expect("write ico");
    render(&tree, 1024).save_png(assets.join("jarvis-1024.png")).expect("png 1024");
    println!("wrote {}", assets.display());
}
