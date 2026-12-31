fn main() {
    slint_build::compile("ui/main.slint").expect("画面の定義をコンパイルできません");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    // 1 番のアイコンは、窓にも使う (main.rs の set_icon)。版の番号は Cargo.toml から入る
    winresource::WindowsResource::new()
        .set_icon_with_id("assets/icon.ico", "1")
        .set_language(0x0411)
        .set("ProductName", "カタトリ")
        .set("FileDescription", "カタトリ")
        .set("CompanyName", "km190112")
        .set("OriginalFilename", "katatori.exe")
        .set("InternalName", "katatori")
        .set(
            "LegalCopyright",
            "Copyright (c) 2026 katagami-dxf contributors",
        )
        .compile()
        .expect("アイコンを exe に入れられません");
}
