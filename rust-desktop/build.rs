fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "local_identity",
            "capture_begin",
            "capture_cancel_pending", "companion_prepare", "companion_cancel", "companion_greet",
            "capture_end",
            "talk_interrupt", "talk_output_finished",
            "talk", "asr_prepare", "caption_preview", "caption_cancel_preview",
            "mic_test_begin","mic_test_end","voice_studio_capture_begin","voice_studio_capture_end","voice_studio_snapshot","voice_studio_create","voice_studio_preview","voice_studio_remove",
            "characters", "save_character", "activate_character", "delete_character", "pick_avatar", "remove_avatar", "export_character", "import_character", "models", "download_model", "cancel_model",
            "archive_history", "archive_set_consent", "archive_delete", "archive_clear",
            "memory_snapshot", "memory_open_view", "memory_link_discord", "memory_set_consent", "memory_save_note", "memory_forget_note", "memory_forget_conversation", "memory_clear",
            "person_memory_snapshot", "person_alias_save", "person_alias_forget", "person_fact_forget",
            "discord_status", "discord_invite", "discord_configure", "discord_open_portal", "discord_start", "discord_stop",
        ]),
    ))
    .expect("failed to generate Soulbot command ACL");
}
