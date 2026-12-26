fn main() {
    // Windows takes the window, taskbar and Start menu icon from the program file.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/icons/sasori.ico");
        winresource::WindowsResource::new()
            .set_icon("assets/icons/sasori.ico")
            .set("ProductName", "Sasori")
            .set("FileDescription", "Sasori")
            .compile()
            .expect("cannot embed the icon");
    }
}
