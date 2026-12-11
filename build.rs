fn main() {
    println!("cargo:rerun-if-changed=assets/airquake.rc");
    println!("cargo:rerun-if-changed=assets/airquake.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // everything, not just the exe, so the unit tests can check the icon is embedded
    embed_resource::compile_for_everything("assets/airquake.rc", embed_resource::NONE)
        .manifest_required()
        .expect("embed the app icon");
}
