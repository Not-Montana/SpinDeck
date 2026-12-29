fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        println!("cargo:rustc-link-lib=mpv");
        println!("cargo:rustc-link-lib=cdio");
        println!("cargo:rustc-link-lib=opengl32");
        println!("cargo:rustc-link-lib=ole32");
        println!("cargo:rustc-link-lib=user32");
        println!("cargo:rustc-link-lib=gdi32");
    } else {
        println!("cargo:rustc-link-lib=mpv");
        println!("cargo:rustc-link-lib=cdio");
        println!("cargo:rustc-link-lib=epoxy");
    }
}
