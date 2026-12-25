fn main() {
    println!("cargo:rerun-if-changed=src/drivers.cpp");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        cc::Build::new()
            .cpp(true)
            .flag_if_supported("/std:c++17")
            .flag_if_supported("/EHsc")
            .file("src/drivers.cpp")
            .compile("rhino_setup");
        for lib in ["setupapi", "newdev", "cfgmgr32", "advapi32", "shell32"] {
            println!("cargo:rustc-link-lib={lib}");
        }
    }
}
