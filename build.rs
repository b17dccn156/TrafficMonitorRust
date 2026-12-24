fn main() {
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-env-changed=WINDRES");
    println!("cargo:rerun-if-env-changed=WINDRES_PREPROCESSOR");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let manifest = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("assets/app.manifest");
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
    } else if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        let root = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
        let output =
            std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("app-manifest.o");
        let windres =
            std::env::var_os("WINDRES").unwrap_or_else(|| "x86_64-w64-mingw32-windres".into());
        let mut command = std::process::Command::new(windres);
        command
            .current_dir(root.join("assets"))
            .args([
                "--input=app.rc",
                "--input-format=rc",
                "--output-format=coff",
                "--target=pe-x86-64",
                "--output",
            ])
            .arg(&output);
        if let Some(preprocessor) = std::env::var_os("WINDRES_PREPROCESSOR") {
            command.arg("--preprocessor").arg(preprocessor).args([
                "--preprocessor-arg=-E",
                "--preprocessor-arg=-xc",
                "--preprocessor-arg=-DRC_INVOKED",
            ]);
        }
        let result = command.status().expect("MinGW resource compiler missing. Install windres or set WINDRES; see README build instructions.");
        assert!(result.success(), "Windows manifest resource compilation failed. Set WINDRES_PREPROCESSOR if your MinGW compiler uses a custom name.");
        println!("cargo:rustc-link-arg={}", output.display());
    }
}
