use std::env;

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rerun-if-changed=src/pdf_raster.c");
        cc::Build::new()
            .file("src/pdf_raster.c")
            .std("c11")
            .opt_level(2)
            .compile("pdf_raster");
        println!("cargo:rustc-link-lib=dl");
    }
}
