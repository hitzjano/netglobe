fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    // Icon and version shown by the Windows Explorer. The variable is about the target, so cross-compiling works too.
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .set("ProductName", "netglobe")
            .set("FileDescription", "netglobe - see which program talks to which server")
            .set("CompanyName", "hitzjano")
            .set("LegalCopyright", "Copyright (c) hitzjano, MIT license")
            .set("InternalName", "netglobe")
            .set("OriginalFilename", "netglobe.exe")
            .set("Comments", "Open source: https://github.com/hitzjano/netglobe")
            .compile()
            .expect("can embed the icon");
    }
}
