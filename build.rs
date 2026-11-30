fn main() {
    println!("cargo:rerun-if-changed=native/macos.m");
    println!("cargo:rerun-if-changed=native/spaces.m");
    println!("cargo:rerun-if-changed=native/skylight_symbols.h");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .files(["native/macos.m", "native/spaces.m"])
            .flag("-fobjc-arc")
            .compile("panegrid_macos");
        for framework in ["AppKit", "ApplicationServices", "Carbon"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
