//! Connects the window to the background engine: page requests become engine
//! commands, and engine updates land in `AppData`.

use std::sync::Arc;
use std::time::Instant;

use getnotic_engine::{
    BackgroundKind as EngineBackgroundKind, Command, Engine, EngineEvent, RecordingUpdate, Stage,
};
use gpui_kit::{App, Context, Entity, Global, SharedString};

use crate::state::{
    AppData, AppEvent, BackgroundItem, BackgroundKind, DownloadProgress, ModelStatus,
    ProcessingStage, RecordingState,
};

/// Signed in with both a token and a user id; logins saved before the user
/// id was stored scan the QR code again.
pub fn getnotic_logged_in() -> bool {
    getnotic_engine::secrets::getnotic_token().is_some()
        && getnotic_engine::secrets::getnotic_user_id().is_some()
}

pub fn complete_getnotic_login(token: &str, user_id: &str) -> anyhow::Result<()> {
    getnotic_engine::secrets::save_getnotic_login(token, user_id)
}

pub struct EngineHandle(pub Arc<Engine>);

impl Global for EngineHandle {}

pub fn send(command: Command, cx: &App) {
    if let Some(engine) = cx.try_global::<EngineHandle>() {
        engine.0.send(command);
    }
}

/// Starts the engine and forwards its events into `data` on the UI thread.
pub fn start(data: &Entity<AppData>, cx: &mut App) -> anyhow::Result<()> {
    if cx.try_global::<EngineHandle>().is_some() {
        return Ok(());
    }
    let (library, settings) = {
        let data = data.read(cx);
        (data.library.clone(), data.settings.clone())
    };
    let (sender, receiver) = smol::channel::unbounded::<EngineEvent>();
    let engine = Engine::start(library, settings, move |event| {
        let _ = sender.send_blocking(event);
    })?;
    cx.set_global(EngineHandle(Arc::new(engine)));
    let data = data.clone();
    cx.spawn(async move |cx| {
        while let Ok(event) = receiver.recv().await {
            cx.update(|cx| {
                data.update(cx, |data, cx| apply(data, event, cx));
                crate::hud::sync(cx);
            });
        }
    })
    .detach();
    Ok(())
}

/// Turns a page request into an engine command. Returns false for requests
/// the app handles itself.
pub fn handle_request(event: &AppEvent, cx: &mut App) -> bool {
    let command = match event {
        AppEvent::StartRecording(audio_source) => Command::StartRecording {
            title: None,
            app_name: None,
            audio_source: *audio_source,
        },
        AppEvent::StopRecording => Command::StopRecording,
        AppEvent::ResumeProcessing(id) => Command::ResumeProcessing(*id),
        AppEvent::ProcessMeeting {
            meeting_id,
            transcribe,
            summarize,
        } => Command::ProcessMeeting {
            meeting_id: *meeting_id,
            transcribe: *transcribe,
            summarize: *summarize,
        },
        AppEvent::AskKnowledge {
            request_id,
            question,
            context,
            history,
            answer_language,
            model_backend,
            model_id,
            reasoning_level,
        } => Command::AskKnowledge {
            request_id: *request_id,
            question: question.clone(),
            context: context.clone(),
            history: history.clone(),
            answer_language: answer_language.clone(),
            model_backend: *model_backend,
            model_id: model_id.clone(),
            reasoning_level: *reasoning_level,
        },
        AppEvent::DownloadResource(id) => Command::DownloadResource(id.clone()),
        AppEvent::CancelResource(id) => Command::CancelResource(id.clone()),
        AppEvent::DeleteResource(id) => Command::DeleteResource(id.clone()),
        AppEvent::LivePreview(command) => Command::LivePreview(*command),
        AppEvent::SettingsChanged => {
            let settings = AppData::global(cx).read(cx).settings.clone();
            Command::UpdateSettings(Box::new(settings))
        }
        _ => return false,
    };
    send(command, cx);
    true
}

fn apply(data: &mut AppData, event: EngineEvent, cx: &mut Context<AppData>) {
    match event {
        EngineEvent::Recording(update) => match update {
            RecordingUpdate::Started {
                meeting,
                has_system_audio,
            } => {
                data.recording = RecordingState::Recording {
                    meeting,
                    started: Instant::now(),
                    elapsed_seconds: 0.0,
                    has_system_audio,
                    mic_level: 0.0,
                    system_level: 0.0,
                };
                data.recording_statuses = Some((
                    "Waiting for audio".into(),
                    if has_system_audio {
                        "Waiting for audio".into()
                    } else {
                        "Not attached".into()
                    },
                ));
                data.reload(cx);
            }
            RecordingUpdate::Levels {
                mic,
                system,
                mic_status,
                system_status,
                elapsed_seconds,
            } => {
                if let RecordingState::Recording {
                    mic_level,
                    system_level,
                    elapsed_seconds: elapsed,
                    ..
                } = &mut data.recording
                {
                    *mic_level = mic;
                    *system_level = system;
                    *elapsed = elapsed_seconds;
                }
                data.recording_statuses = Some((mic_status.into(), system_status.into()));
            }
            RecordingUpdate::Stopped {
                meeting_id,
                session_uuid_received,
                warnings,
            } => {
                if let RecordingState::Recording {
                    meeting,
                    elapsed_seconds,
                    ..
                } = &data.recording
                {
                    let minutes = (elapsed_seconds / 60.0).round().max(1.0) as u64;
                    crate::desktop::notify_recording_saved(meeting.display_title(), minutes);
                }
                data.recording = RecordingState::Idle;
                data.recording_statuses = None;
                if let Some(first) = warnings.iter().find(|warning| {
                    !warning.starts_with("Real-time transcription")
                        && !warning.starts_with("Recording audio dropped")
                }) {
                    data.show_error(first.clone(), cx);
                }
                crate::desktop::show_main_window(cx);
                if let Some(target) = data.leave_live_after_stop.take() {
                    data.finish_live_exit(target, cx);
                    data.reload(cx);
                } else if session_uuid_received || !data.settings.model_source.is_official() {
                    data.reload_and_open_meeting(meeting_id, cx);
                } else {
                    data.reload(cx);
                    log::info!(
                        "recording stopped without real-time session UUID; staying on live transcription"
                    );
                }
            }
            RecordingUpdate::Failed { message } => {
                data.recording = RecordingState::Idle;
                data.leave_live_after_stop = None;
                data.show_error(message, cx);
            }
        },
        EngineEvent::Processing { meeting_id, stage } => match stage {
            Some(stage) => {
                let stage = convert_stage(stage);
                data.processing.insert(meeting_id, stage);
            }
            None => {
                data.processing.remove(&meeting_id);
            }
        },
        EngineEvent::LibraryChanged => data.reload(cx),
        EngineEvent::AskMeetingResult { .. } => {}
        EngineEvent::AskKnowledgeResult { request_id, result } => {
            data.ask_knowledge_results.push((request_id, result));
        }
        EngineEvent::Download(update) => {
            if update.finished {
                let tool = getnotic_engine::link_download::Tool::from_resource_id(&update.id);
                let name = tool.map_or_else(
                    || crate::pages::settings::models::model_name(&update.id),
                    |tool| tool.label().to_string(),
                );
                data.downloads.remove(&update.id);
                let message = if tool.is_some()
                    || matches!(
                        update.id.as_str(),
                        crate::pages::settings::models::RUNTIME_ID
                            | getnotic_ai::pdf_ocr::MODEL_ID
                            | getnotic_ai::pdf_ocr::PDFIUM_ID
                    ) {
                    getnotic_i18n::format("{name} installed and ready to use.", &[("name", name)])
                } else {
                    getnotic_i18n::format(
                        "{name} downloaded. You can select it in Model Configuration.",
                        &[("name", name)],
                    )
                };
                data.show_message(message, cx);
            } else if let Some(error) = update.error {
                data.downloads.insert(
                    update.id,
                    DownloadProgress {
                        done_bytes: 0,
                        total_bytes: 0,
                        error: Some(error.into()),
                    },
                );
            } else {
                data.downloads.insert(
                    update.id,
                    DownloadProgress {
                        done_bytes: update.done_bytes,
                        total_bytes: update.total_bytes,
                        error: None,
                    },
                );
            }
        }
        EngineEvent::Models(status) => {
            data.models = ModelStatus {
                installed: status.installed,
                transcription_ready: status.transcription_ready,
                think_ready: status.think_ready,
                embeddings_ready: status.embeddings_ready,
                runtime_backend: status.runtime_backend.map(SharedString::from),
                runtime_needs_check: status.runtime_needs_check,
                runtime_storage: status.runtime_storage,
            };
        }
        EngineEvent::Digest { running } => data.digest_running = running,
        EngineEvent::Background(items) => {
            data.background = items
                .into_iter()
                .map(|item| BackgroundItem {
                    id: item.id.into(),
                    kind: match item.kind {
                        EngineBackgroundKind::Meeting => BackgroundKind::Meeting,
                        EngineBackgroundKind::Digest => BackgroundKind::Digest,
                        EngineBackgroundKind::Download => BackgroundKind::Download,
                        EngineBackgroundKind::Reindex => BackgroundKind::Reindex,
                    },
                    title: item.title.into(),
                    detail: item.detail.into(),
                    progress: item.progress,
                })
                .collect();
        }
        EngineEvent::Message { text, is_error } => {
            if is_error {
                data.show_error(text, cx);
            } else {
                data.show_message(text, cx);
            }
        }
        EngineEvent::LivePreview(preview) => {
            if data.live_preview.state != preview.state {
                log::info!(
                    "live preview UI state: {:?} -> {:?}",
                    data.live_preview.state,
                    preview.state
                );
            }
            data.live_preview = preview;
        }
    }
    cx.notify();
}

/*fn schedule_hud_dismiss(cx: &mut Context<AppData>, after: Duration) {
    cx.spawn(async move |this, cx| {
        smol::Timer::after(after).await;
        let _ = this.update(cx, |data, cx| {
            if matches!(
                data.dictation,
                DictationHud::Notice(_) | DictationHud::Failed(_)
            ) {
                data.dictation = DictationHud::Idle;
                cx.notify();
            }
        });
        cx.update(crate::hud::sync);
    })
    .detach();
}*/

fn convert_stage(stage: Stage) -> ProcessingStage {
    match stage {
        Stage::Queued => ProcessingStage::Queued,
        Stage::WaitingForModels { kind, models } => ProcessingStage::WaitingForModels {
            kind,
            models: models.into_iter().map(Into::into).collect(),
        },
        Stage::PreparingModel(name) => ProcessingStage::PreparingModel(name.into()),
        Stage::Transcribing => ProcessingStage::Transcribing,
        Stage::IdentifyingSpeakers => ProcessingStage::IdentifyingSpeakers,
        Stage::Summarizing => ProcessingStage::Summarizing,
        Stage::Failed(message) => ProcessingStage::Failed(message.into()),
    }
}
