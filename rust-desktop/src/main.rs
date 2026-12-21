#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::Serialize;
use soulbot_core::{
    ChatMessage, TalkCoordinator, TalkRuntime,
    engines::{LlamaConfig, LocalVoiceRuntime, PiperConfig, WhisperConfig},
};
use std::{
    env,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tauri::{
    AppHandle, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindow, WindowEvent,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    webview::{NewWindowResponse, PermissionKind, PermissionResponse, WebviewWindowBuilder},
};

const MAIN_WINDOW: &str = "main";
const FRAME_LIMIT: usize = 44 + 12 * 16_000 * 2;

struct Desktop {
    coordinator: Arc<TalkCoordinator>,
    active_capture: Arc<AtomicU64>,
    next_capture: AtomicU64,
    runtime: Mutex<Option<Arc<LocalVoiceRuntime>>>,
    soul: Arc<str>,
}

impl Desktop {
    fn new() -> Self {
        Self {
            coordinator: Arc::new(TalkCoordinator::new()),
            active_capture: Arc::new(AtomicU64::new(0)),
            next_capture: AtomicU64::new(1),
            runtime: Mutex::new(None),
            soul: env::var("SOULBOT_SOUL")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .map(|value| value.chars().take(8_000).collect::<String>().into())
                .unwrap_or_else(|| Arc::from("You are Soulbot, a local voice assistant.")),
        }
    }

    fn runtime_slot(&self) -> MutexGuard<'_, Option<Arc<LocalVoiceRuntime>>> {
        self.runtime
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn disarm(&self, lease: Option<u64>) {
        let mut runtime = self.runtime_slot();
        if lease.is_some_and(|id| id == 0 || id != self.active_capture.load(Ordering::SeqCst)) {
            return;
        }
        self.active_capture.store(0, Ordering::SeqCst);
        self.coordinator.stop();
        // An in-flight worker may retain an Arc until cancellation unwinds. The local
        // engine runtime and warm process are dropped when the last worker releases it.
        runtime.take();
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TalkStatus<'a> {
    request_id: &'a str,
    stage: &'a str,
    message: &'a str,
}

#[derive(Serialize)]
struct Reply {
    transcript: String,
    reply: String,
    wav: Vec<u8>,
}

fn configured_file(key: &str, required: bool) -> Result<Option<PathBuf>, String> {
    let path = env::var_os(key)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    match path {
        Some(path) if path.is_absolute() && path.is_file() => Ok(Some(path)),
        Some(_) => Err(format!("{key} must name an absolute path to a local file.")),
        None if required => Err(format!(
            "Set {key} before starting desktop Talk; no audio was collected."
        )),
        None => Ok(None),
    }
}

fn required_file(key: &str) -> Result<PathBuf, String> {
    configured_file(key, true)?.ok_or_else(|| format!("{key} is missing."))
}

fn configured_runtime() -> Result<LocalVoiceRuntime, String> {
    LocalVoiceRuntime::new(
        WhisperConfig {
            executable: required_file("SOULBOT_WHISPER_BIN")?,
            model: required_file("SOULBOT_WHISPER_MODEL")?,
            language: env::var("SOULBOT_WHISPER_LANGUAGE")
                .ok()
                .filter(|v| !v.is_empty()),
        },
        LlamaConfig {
            executable: required_file("SOULBOT_LLAMA_BIN")?,
            model: required_file("SOULBOT_LLAMA_MODEL")?,
            model_id: "soulbot-local".into(),
            context_size: Some(4096),
            thinking: false,
        },
        PiperConfig {
            executable: required_file("SOULBOT_PIPER_BIN")?,
            model: required_file("SOULBOT_PIPER_MODEL")?,
            config: configured_file("SOULBOT_PIPER_CONFIG", false)?,
        },
    )
    .map_err(|error| error.to_string())
}

struct CaptureRuntime<'a> {
    runtime: &'a LocalVoiceRuntime,
    capture: &'a AtomicU64,
    id: u64,
}

impl CaptureRuntime<'_> {
    fn check(&self) -> Result<(), String> {
        (self.capture.load(Ordering::SeqCst) == self.id)
            .then_some(())
            .ok_or_else(|| "Talk was stopped.".into())
    }
}

impl TalkRuntime for CaptureRuntime<'_> {
    fn transcribe(&self, wav: &[u8], cancel: &AtomicBool) -> Result<String, String> {
        self.check()?;
        self.runtime.transcribe(wav, cancel)
    }

    fn reply(&self, messages: &[ChatMessage], cancel: &AtomicBool) -> Result<String, String> {
        self.check()?;
        self.runtime.reply(messages, cancel)
    }

    fn synthesize(&self, text: &str, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
        self.check()?;
        self.runtime.synthesize(text, cancel)
    }
}

fn require_main(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == MAIN_WINDOW {
        Ok(())
    } else {
        Err("Only the Soulbot workspace can request a Talk session.".into())
    }
}

#[tauri::command]
fn capture_begin(window: WebviewWindow, desktop: State<'_, Desktop>) -> Result<u64, String> {
    require_main(&window)?;
    let mut slot = desktop.runtime_slot();
    if slot.is_some() {
        return Err("A desktop microphone session is already active.".into());
    }
    let runtime = Arc::new(configured_runtime()?);
    let id = desktop.next_capture.fetch_add(1, Ordering::SeqCst);
    *slot = Some(runtime);
    desktop.active_capture.store(id, Ordering::SeqCst);
    Ok(id)
}

#[tauri::command]
fn capture_end(
    window: WebviewWindow,
    desktop: State<'_, Desktop>,
    capture_id: u64,
) -> Result<(), String> {
    require_main(&window)?;
    desktop.disarm(Some(capture_id));
    Ok(())
}

#[tauri::command]
fn talk_interrupt(
    window: WebviewWindow,
    desktop: State<'_, Desktop>,
    request_id: String,
) -> Result<(), String> {
    require_main(&window)?;
    if !valid_request_id(&request_id) {
        return Err("Invalid Talk request ID.".into());
    }
    desktop.coordinator.interrupt(&request_id);
    Ok(())
}

fn valid_request_id(request: &str) -> bool {
    !request.is_empty()
        && request.len() <= 80
        && request
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[tauri::command]
async fn talk(
    window: WebviewWindow,
    desktop: State<'_, Desktop>,
    capture_id: u64,
    request_id: String,
    wav: Vec<u8>,
) -> Result<Reply, String> {
    require_main(&window)?;
    if capture_id == 0 || desktop.active_capture.load(Ordering::SeqCst) != capture_id {
        return Err("Start Talk from the desktop workspace first.".into());
    }
    if !valid_request_id(&request_id) || !(44..=FRAME_LIMIT).contains(&wav.len()) {
        return Err("Invalid Talk request or audio length.".into());
    }
    let coordinator = Arc::clone(&desktop.coordinator);
    let runtime = {
        let slot = desktop.runtime_slot();
        if desktop.active_capture.load(Ordering::SeqCst) != capture_id {
            return Err("Talk was stopped.".into());
        }
        slot.as_ref()
            .cloned()
            .ok_or_else(|| "No local Talk runtime is active.".to_string())?
    };
    let soul = Arc::clone(&desktop.soul);
    let active = Arc::clone(&desktop.active_capture);
    tauri::async_runtime::spawn_blocking(move || {
        if active.load(Ordering::SeqCst) != capture_id {
            return Err("Talk was stopped.".into());
        }
        let reply = coordinator
            .talk(
                &CaptureRuntime {
                    runtime: &runtime,
                    capture: &active,
                    id: capture_id,
                },
                &request_id,
                &wav,
                &soul,
                |stage, transcript| {
                    if active.load(Ordering::SeqCst) != capture_id {
                        return;
                    }
                    let (stage, message) = match stage.as_str() {
                        "transcribing" => ("transcribing", "Transcribing locally…"),
                        "thinking" => ("thinking", transcript),
                        "speaking" => ("synthesizing", "Rendering the reply voice locally…"),
                        _ => ("listening", "Listening for your next turn."),
                    };
                    let _ = window.emit_to(
                        tauri::EventTarget::webview_window(MAIN_WINDOW),
                        "soulbot:status",
                        TalkStatus {
                            request_id: &request_id,
                            stage,
                            message,
                        },
                    );
                },
            )
            .map_err(|error| error.to_string())?;
        if active.load(Ordering::SeqCst) != capture_id {
            return Err("Talk was stopped.".into());
        }
        Ok(Reply {
            transcript: reply.transcript,
            reply: reply.reply,
            wav: reply.wav,
        })
    })
    .await
    .map_err(|_| "The local Talk worker stopped.".to_string())?
}

fn workspace(app: &AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        window.show()?;
        window.unminimize()?;
        return window.set_focus();
    }

    let window = WebviewWindowBuilder::new(app, MAIN_WINDOW, WebviewUrl::App("index.html".into()))
        .title("Soulbot")
        .inner_size(700.0, 660.0)
        .min_inner_size(350.0, 475.0)
        .devtools(false)
        .on_navigation(|url| {
            let bundled_origin = matches!(
                (url.scheme(), url.host_str()),
                ("tauri", Some("localhost"))
                    | ("http", Some("tauri.localhost"))
                    | ("https", Some("tauri.localhost"))
            );
            bundled_origin
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && matches!(url.path(), "" | "/" | "/index.html")
        })
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_permission_request(|webview, permission| {
            let armed = webview
                .state::<Desktop>()
                .active_capture
                .load(Ordering::SeqCst)
                != 0;
            match permission {
                PermissionKind::Microphone | PermissionKind::Autoplay if armed => {
                    PermissionResponse::Allow
                }
                _ => PermissionResponse::Deny,
            }
        })
        .build()?;
    let teardown = app.clone();
    window.on_window_event(move |event| {
        if matches!(
            event,
            WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed
        ) {
            teardown.state::<Desktop>().disarm(None);
        }
    });
    Ok(())
}

fn stop_capture(app: &AppHandle) {
    app.state::<Desktop>().disarm(None);
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.emit_to(
            tauri::EventTarget::webview_window(MAIN_WINDOW),
            "soulbot:stop-listening",
            (),
        );
    }
}

fn main() {
    let app = tauri::Builder::default()
        .manage(Desktop::new())
        .invoke_handler(tauri::generate_handler![
            capture_begin,
            capture_end,
            talk_interrupt,
            talk
        ])
        .setup(|app| {
            let open = MenuItem::with_id(app, "open", "Open Soulbot", true, None::<&str>)?;
            let hide = MenuItem::with_id(app, "hide", "Close workspace", true, None::<&str>)?;
            let stop = MenuItem::with_id(app, "stop", "Stop listening", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit Soulbot", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &hide, &stop, &quit])?;
            let mut tray = TrayIconBuilder::new()
                .tooltip("Soulbot")
                .show_menu_on_left_click(false)
                .menu(&menu)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => {
                        let _ = workspace(app);
                    }
                    "hide" => {
                        stop_capture(app);
                        if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                            let _ = window.close();
                        }
                    }
                    "stop" => stop_capture(app),
                    "quit" => {
                        stop_capture(app);
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if matches!(
                        event,
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        }
                    ) {
                        let _ = workspace(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            workspace(app.handle())?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to initialize Soulbot");
    app.run(|_, event| {
        // Closing the final workspace keeps the explicitly visible tray alive.
        // AppHandle::exit(0) requests an explicit exit code.
        if let RunEvent::ExitRequested {
            api, code: None, ..
        } = event
        {
            api.prevent_exit();
        }
    });
}
