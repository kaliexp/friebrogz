//! Embeds the application icon into the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../packaging/icons/friebrogz.ico");
    embed_windows_resources();
}

#[cfg(windows)]
fn embed_windows_resources() {
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("../../packaging/icons/friebrogz.ico");
    resource.set("ProductName", "Friebrogz");
    resource.set("FileDescription", "Friebrogz");
    resource.compile().expect("failed to embed the Windows icon resource");
}

#[cfg(not(windows))]
fn embed_windows_resources() {}
