fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../indexer/index/name_match.c");
    println!("cargo:rerun-if-changed=../indexer/index/name_match.h");
    cc::Build::new()
        .file("../indexer/index/name_match.c")
        .compile("jffi_name_match");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
    } else {
        println!("cargo:rustc-link-lib=normaliz");
    }
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=BUILD_NUMBER");
        println!("cargo:rerun-if-changed=assets/icon.rc");
        println!("cargo:rerun-if-changed=assets/icon.ico");
        println!("cargo:rerun-if-changed=assets/icon-dark.ico");
        let version = env!("CARGO_PKG_VERSION");
        let build = include_str!("BUILD_NUMBER").trim().parse::<u16>().unwrap();
        let file_version = format!("{version}.{build}");
        let resource =
            std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("jffi_app.rc");
        std::fs::write(
            &resource,
            include_str!("assets/icon.rc")
                .replace("@NUMERIC_VERSION@", &file_version.replace('.', ","))
                .replace("@FILE_VERSION@", &file_version)
                .replace("@PRODUCT_VERSION@", version),
        )
        .unwrap();
        embed_resource::compile_for(
            resource,
            ["jffi"],
            embed_resource::ParamsIncludeDirs(["assets"]),
        )
        .manifest_optional()
        .expect("Could not embed the JFFI application icon");
    }
}
