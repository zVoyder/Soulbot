fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "capture_begin",
            "capture_end",
            "talk_interrupt",
            "talk",
        ]),
    ))
    .expect("failed to generate Soulbot command ACL");
}
