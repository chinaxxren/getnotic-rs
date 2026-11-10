//! Privacy & Data: where data lives, meeting retention and remote processing
//! and capture exclusions.

use crate::i18n::h_flex;
use getnotic_core::settings::SummarizerBackend;
use gpui_kit::component::slider::Slider;
use gpui_kit::component::v_flex;
use gpui_kit::{AppContext as _, Context, ParentElement as _, SharedString, Styled as _, px};

use super::{Section, SettingsPage};
use crate::theme::LbThemeExt as _;
use crate::ui::{self, Ico, settings_row};

fn days_label(days: u32) -> String {
    if days == 1 {
        getnotic_i18n::tr("1 day").into()
    } else {
        getnotic_i18n::format("{days} days", &[("days", format!("{}", days))])
    }
}

impl SettingsPage {
    fn set_meetings_access(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.meetings_access = Some(enabled);
        let paths = self.data.read(cx).library.paths().clone();
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    getnotic_core::access::set_meetings_access(&paths, enabled)
                })
                .await;
            if let Err(err) = result {
                data.update(cx, |data, cx| {
                    data.show_error(
                        getnotic_i18n::format(
                            "Could not change agent access: {err}",
                            &[("err", format!("{}", err))],
                        ),
                        cx,
                    )
                });
            }
            let _ = this.update(cx, |this, cx| this.reload_access(cx));
        })
        .detach();
        cx.notify();
    }

    pub(super) fn privacy_sections(&mut self, cx: &mut Context<Self>) -> Vec<Section> {
        let (settings, root) = {
            let data = self.data.read(cx);
            (
                data.settings.clone(),
                data.library.paths().root().to_path_buf(),
            )
        };
        let lb = cx.lb().clone();

        let where_text = if settings.think_is_local() {
            getnotic_i18n::tr("Audio, transcripts, and captured context stay on this PC. Network access is limited to model downloads and optional Agent Mode setup.").to_string()
        } else {
            let backend = match settings.summarizer_backend {
                SummarizerBackend::Ollama => getnotic_i18n::tr("Ollama"),
                SummarizerBackend::ChatGptPlan => getnotic_i18n::tr("ChatGPT plan"),
                SummarizerBackend::ClaudePlan => getnotic_i18n::tr("Claude plan"),
                _ => getnotic_i18n::tr("OpenAI-compatible server"),
            };
            getnotic_i18n::format(
                "Audio stays on this PC. Transcripts and approved context may be sent to your remote Think model ({backend}). Other network access is for model downloads and optional Agent Mode setup.",
                &[("backend", backend.to_string())],
            )
        };
        let local = settings.think_is_local();
        let root_text: SharedString = root.display().to_string().into();
        let where_row = h_flex()
            .gap(px(10.))
            .items_start()
            .child(ui::icon(
                if local {
                    Ico::ShieldCheck
                } else {
                    Ico::Network
                },
                px(16.),
                if local {
                    lb.accent_text
                } else {
                    lb.attention_text
                },
            ))
            .child(settings_row::help(where_text, cx).flex_1().min_w_0());
        let open_root = root.clone();
        let data_section = Section::new(getnotic_i18n::tr("Where your data lives"))
            .row(
                "settings.whereData",
                settings_row::content_row("settings.whereData", where_row, false, cx),
            )
            .row(
                "settings.libraryLocation",
                settings_row::row(
                    "settings.libraryLocation",
                    getnotic_i18n::tr("Library location"),
                    Some(getnotic_i18n::tr("Meetings, day memory, and the search index.").into()),
                    v_flex().items_end().max_w(px(320.)).child(
                        settings_row::link_button(
                            "settings-library-path",
                            root_text,
                            move |_, cx| cx.open_with_system(&open_root),
                            cx,
                        )
                        .truncate(),
                    ),
                    self.is_focused("settings.libraryLocation"),
                    cx,
                ),
            );

        let days = settings.retention_days.clamp(1, 90);
        let _retention = Section::new(getnotic_i18n::tr("Local memory retention"))
            .row(
                "settings.retentionDays",
                settings_row::stacked_row(
                    "settings.retentionDays",
                    getnotic_i18n::format("Keep local memory {0}", &[("0", days_label(days).to_string())]),
                    Some(getnotic_i18n::tr("Local diagnostic and agent records expire after this period. Meetings are never removed.").into()),
                    Slider::new(&self.retention_slider).w_full(),
                    self.is_focused("settings.retentionDays"),
                    cx,
                ),
            )
            .row(
                "settings.retentionNote",
                settings_row::content_row(
                    "settings.retentionNote",
                    settings_row::help(getnotic_i18n::tr("Retention doesn't change day digests or files you export. Remove exported files from their folders."), cx),
                    false,
                    cx,
                ),
            );

        let page = cx.entity();
        let meetings_page = page.clone();
        let meetings_on = self.meetings_access.unwrap_or(false);
        let agents = Section::new(getnotic_i18n::tr("External agents"))
            .row(
                "settings.agentAccess",
                settings_row::row(
                    "settings.agentAccess",
                    getnotic_i18n::tr("Allow external agents to read your meeting library"),
                    Some(getnotic_i18n::tr("Lets MCP clients and the getnotic-cli skill (Claude, Cursor, …) list, read, search, and ask about your meetings — read-only and on this PC only. Off by default.").into()),
                    settings_row::switch("settings.agentAccess", meetings_on, move |on, _, cx| {
                        meetings_page.update(cx, |page, cx| page.set_meetings_access(on, cx))
                    }),
                    self.is_focused("settings.agentAccess"),
                    cx,
                ),
            );
        let links = Section::new(None).row(
            "settings.privacyLinks",
            settings_row::content_row(
                "settings.privacyLinks",
                h_flex()
                    .gap(px(16.))
                    .child(settings_row::link_button(
                        "settings-privacy-policy",
                        getnotic_i18n::tr("Privacy Policy"),
                        |_, cx| cx.open_url("https://www.getnotic.com/privacy"),
                        cx,
                    ))
                    .child(settings_row::link_button(
                        "settings-support",
                        getnotic_i18n::tr("Support"),
                        |_, cx| cx.open_url("https://www.getnotic.com/support"),
                        cx,
                    )),
                false,
                cx,
            ),
        );

        vec![data_section, agents, links]
    }
}
