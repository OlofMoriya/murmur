fn main() {
    println!("cargo:rerun-if-changed=native/macos.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("native/macos.m")
            .flag("-fobjc-arc")
            .compile("panegrid_macos");
        for framework in ["AppKit", "ApplicationServices", "Carbon"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
