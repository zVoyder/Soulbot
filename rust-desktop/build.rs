fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "capture_begin",
            "capture_cancel_pending",
            "capture_end",
            "talk_interrupt", "talk_output_finished",
            "talk",
            "characters", "save_character", "activate_character", "pick_avatar", "remove_avatar", "models", "download_model", "cancel_model",
            "archive_history", "archive_set_consent", "archive_delete", "archive_clear",
            "memory_snapshot", "memory_set_consent", "memory_save_note", "memory_forget_note", "memory_clear",
            "discord_status", "discord_configure", "discord_forget", "discord_start", "discord_stop",
        ]),
    ))
    .expect("failed to generate Soulbot command ACL");
}
