fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "capture_begin",
            "capture_cancel_pending",
            "capture_end",
            "talk_interrupt", "talk_output_finished",
            "talk", "caption_preview", "caption_cancel_preview",
            "characters", "save_character", "activate_character", "pick_avatar", "remove_avatar", "export_character", "import_character", "models", "download_model", "cancel_model",
            "archive_history", "archive_set_consent", "archive_delete", "archive_clear",
            "memory_snapshot", "memory_set_consent", "memory_save_note", "memory_forget_note", "memory_clear",
            "person_memory_snapshot", "person_alias_save", "person_alias_forget", "person_fact_forget",
            "discord_status", "discord_invite",
        ]),
    ))
    .expect("failed to generate Soulbot command ACL");
}
