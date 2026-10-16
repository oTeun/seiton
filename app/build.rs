//! Embeds the app icon (assets/icon/seiton.ico) into seiton.exe. Only Windows targets get a
//! resource; elsewhere this does nothing, so Linux builds need no resource compiler. MSVC
//! builds use rc.exe from the Windows SDK, GNU builds windres or llvm-rc.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=seiton.rc");
    println!("cargo:rerun-if-changed=../assets/icon/seiton.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("seiton.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("embedding the app icon (seiton.rc) failed");
    }
}
