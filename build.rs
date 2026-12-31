fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    // Icon and version shown by the Windows Explorer.
    #[cfg(windows)]
    winresource::WindowsResource::new().set_icon("assets/icon.ico").compile().expect("can embed the icon");
}
