//! Windows: embeds the icon in landleft.exe, so Explorer and the Start menu show it (the window icon alone only appears
//! once the program runs).

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("../../assets/landleft.ico");
        resource.compile().expect("embedding the icon in landleft.exe");
    }
    println!("cargo:rerun-if-changed=../../assets/landleft.ico");
}
