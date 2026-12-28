//! Embeds `assets/icon.ico` and Windows file metadata into `MyQR.exe`.
//!
//! Run `cargo run --example render_assets` after editing `assets/icon.svg` to
//! regenerate `assets/icon.ico` and `assets/icon_64.png`.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    #[cfg(windows)]
    {
        const ICON: &str = "assets/icon.ico";
        if std::path::Path::new(ICON).exists() {
            let mut res = winresource::WindowsResource::new();
            res.set_icon(ICON);
            res.set("ProductName", "MyQR");
            res.set("FileDescription", "MyQR - Resizable See-Through Screen Barcode Scanner");
            res.compile().expect("failed to compile Windows icon resource");
        } else {
            println!(
                "cargo:warning=assets/icon.ico not found; run `cargo run --example render_assets` to generate it."
            );
        }
    }
}
