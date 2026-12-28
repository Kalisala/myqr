use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;
use std::fs;
use std::path::PathBuf;

fn main() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .expect("repo root");

    let opt = usvg::Options::default();

    let preview_dir = repo_root.join("target/icon-preview");
    fs::create_dir_all(&preview_dir).expect("create preview dir");

    let icon_svg = fs::read(repo_root.join("assets/icon.svg")).expect("read assets/icon.svg");
    let icon_tree = usvg::Tree::from_data(&icon_svg, &opt).expect("parse assets/icon.svg");

    let icon_64 = render_svg_png(&icon_tree, 64);
    fs::write(repo_root.join("assets/icon_64.png"), &icon_64).expect("write assets/icon_64.png");

    let icon_256 = render_svg_png(&icon_tree, 256);
    fs::write(preview_dir.join("icon_256.png"), &icon_256).expect("write preview icon_256.png");

    let ico_frames: Vec<(u32, Vec<u8>)> = [16u32, 24, 32, 48, 64, 128, 256]
        .iter()
        .map(|&s| (s, render_svg_png(&icon_tree, s)))
        .collect();
    let ico_bytes = build_png_ico(&ico_frames);
    fs::write(repo_root.join("assets/icon.ico"), &ico_bytes).expect("write assets/icon.ico");

    println!(
        "Rendered assets/icon.ico ({} frames, {} bytes), assets/icon_64.png ({} bytes), and target/icon-preview/icon_256.png",
        ico_frames.len(),
        ico_bytes.len(),
        icon_64.len()
    );
}

fn render_svg_png(tree: &usvg::Tree, size: u32) -> Vec<u8> {
    let mut pixmap = Pixmap::new(size, size).expect("pixmap");
    let src = tree.size();
    let sx = size as f32 / src.width();
    let sy = size as f32 / src.height();
    resvg::render(tree, Transform::from_scale(sx, sy), &mut pixmap.as_mut());
    pixmap.encode_png().expect("encode png")
}

fn build_png_ico(frames: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let count = frames.len() as u16;
    let header_len = 6 + (frames.len() * 16);
    let total_payload: usize = frames.iter().map(|(_, p)| p.len()).sum();
    let mut out = Vec::with_capacity(header_len + total_payload);

    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset = header_len as u32;
    for (dim, png) in frames {
        let b_dim: u8 = if *dim >= 256 { 0 } else { *dim as u8 };
        out.push(b_dim);
        out.push(b_dim);
        out.push(0);
        out.push(0);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }

    for (_, png) in frames {
        out.extend_from_slice(png);
    }
    out
}
