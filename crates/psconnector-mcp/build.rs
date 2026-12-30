//! Embeds the app's icon in the Windows .exe file.

#[cfg(windows)]
fn main() {
    let ico = "../psconnector-view/assets/icon.ico";
    println!("cargo:rerun-if-changed={ico}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new().set_icon(ico).compile().expect("cannot embed the .exe icon");
    }
}

#[cfg(not(windows))]
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}
