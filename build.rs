fn main() {
    println!("cargo:rerun-if-changed=assets/codex_cursor_menu.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resources = winresource::WindowsResource::new();
        resources
            .set_icon("assets/codex_cursor_menu.ico")
            .set_manifest_file("assets/app.manifest");
        resources
            .compile()
            .expect("Windows icon and Per-Monitor-V2 manifest must compile");
    }
}
