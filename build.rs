fn main() {
    println!("cargo:rerun-if-changed=assets/airquake.rc");
    println!("cargo:rerun-if-changed=assets/airquake.ico");
    // the target, not the host: the Windows exe is cross-compiled from WSL
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_resources();
    }
}

fn embed_windows_resources() {
    // everything, not just the exe, so the unit tests can check the icon is embedded
    embed_resource::compile_for_everything("assets/airquake.rc", embed_resource::NONE)
        .manifest_required()
        .expect("embed the app icon");
}
