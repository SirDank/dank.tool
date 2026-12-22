fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        static_vcruntime::metabuild();

        let mut res = winresource::WindowsResource::new();
        if std::path::Path::new("assets/dankware.ico").exists() {
            res.set_icon("assets/dankware.ico");
        }
        res.set("ProductName", "dank-tool")
            .set(
                "FileDescription",
                "dank-tool — Software Patcher Platform & MC Scanner",
            )
            .set("OriginalFilename", "dank-tool.exe")
            .set("CompanyName", "Dankware")
            .set("LegalCopyright", "Copyright (C) 2026 SirDank");
        res.compile().expect("failed to compile Windows resources");
    }
    println!("cargo:rerun-if-changed=assets/dankware.ico");
    println!("cargo:rerun-if-changed=locales");
}
