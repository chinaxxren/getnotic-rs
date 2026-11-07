//! 手动总结 for an official meeting, as the web meeting page does it
//! (`useMeetingSummaryGenerate.ts`, `MeetingRightClassnotesTab.ts`): a
//! dialog with the template groups as tabs, the group's templates as cards
//! and the summary language, then 生成总结 submits (`/api2/summary/submit`),
//! downloads the new summary and rebuilds the mind map from it.
//!
//! The dialog is GPUI Kit's `open_dialog`, which every desktop platform has.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use getnotic_ai::getnotic_summary::{
    SummaryClient, SummaryGroup, SummaryTemplate, first_template, ordered_groups,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderImage, StatefulInteractiveElement as _, Styled as _, Task, Window,
    div, img, px,
};

use super::MeetingsPage;
use super::official::Load;
use crate::i18n::h_flex;
use crate::ui::{Ico, echo};

/// Summary content languages supported by the transcription service.
const LANGUAGES: [(&str, &str); 60] = [
    ("en", "English"),
    ("es", "Spanish"),
    ("zh", "Chinese"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("fr", "French"),
    ("de", "German"),
    ("ar", "Arabic"),
    ("ms", "Malay"),
    ("id", "Indonesian"),
    ("vi", "Vietnamese"),
    ("ru", "Russian"),
    ("hi", "Hindi"),
    ("af", "Afrikaans"),
    ("sq", "Albanian"),
    ("az", "Azerbaijani"),
    ("eu", "Basque"),
    ("be", "Belarusian"),
    ("bn", "Bengali"),
    ("bs", "Bosnian"),
    ("bg", "Bulgarian"),
    ("ca", "Catalan"),
    ("hr", "Croatian"),
    ("cs", "Czech"),
    ("da", "Danish"),
    ("nl", "Dutch"),
    ("et", "Estonian"),
    ("fi", "Finnish"),
    ("gl", "Galician"),
    ("el", "Greek"),
    ("gu", "Gujarati"),
    ("he", "Hebrew"),
    ("hu", "Hungarian"),
    ("it", "Italian"),
    ("kn", "Kannada"),
    ("kk", "Kazakh"),
    ("lv", "Latvian"),
    ("lt", "Lithuanian"),
    ("mk", "Macedonian"),
    ("ml", "Malayalam"),
    ("mr", "Marathi"),
    ("no", "Norwegian"),
    ("fa", "Persian"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("pa", "Punjabi"),
    ("ro", "Romanian"),
    ("sr", "Serbian"),
    ("sk", "Slovak"),
    ("sl", "Slovenian"),
    ("sw", "Swahili"),
    ("sv", "Swedish"),
    ("tl", "Tagalog"),
    ("ta", "Tamil"),
    ("te", "Telugu"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("ur", "Urdu"),
    ("cy", "Welsh"),
];

#[derive(Default)]
pub(crate) struct Manual {
    /// The server meeting the picker belongs to.
    meeting: Option<String>,
    groups: Vec<SummaryGroup>,
    templates: Vec<SummaryTemplate>,
    icon_images: HashMap<String, Arc<RenderImage>>,
    group: Option<i64>,
    template: Option<i64>,
    /// Summary language code; empty means `zh-CN`.
    language: String,
    loading: bool,
    submitting: bool,
    error: Option<String>,
    _task: Option<Task<()>>,
    _icon_task: Option<Task<()>>,
}

static ICON_CACHE: OnceLock<moka::sync::Cache<String, Arc<Vec<u8>>>> = OnceLock::new();

fn icon_cache() -> &'static moka::sync::Cache<String, Arc<Vec<u8>>> {
    ICON_CACHE.get_or_init(|| moka::sync::Cache::builder().max_capacity(256).build())
}

fn icon_url(url: &str) -> String {
    if url.starts_with("http://") || url.starts_with("https://") {
        url.to_string()
    } else {
        format!(
            "{}{}",
            getnotic_core::config::Config::global()
                .base_url()
                .trim_end_matches('/'),
            if url.starts_with('/') {
                url.to_string()
            } else {
                format!("/{url}")
            }
        )
    }
}

fn fetch_icon(url: &str) -> Result<Arc<RenderImage>, String> {
    let url = icon_url(url);
    let bytes = if let Some(bytes) = icon_cache().get(&url) {
        bytes
    } else {
        let bytes = ureq::get(&url)
            .call()
            .map_err(|err| format!("download template icon: {err}"))?
            .into_body()
            .read_to_vec()
            .map_err(|err| format!("read template icon: {err}"))?;
        let bytes = Arc::new(bytes);
        icon_cache().insert(url, bytes.clone());
        bytes
    };
    let image = image::load_from_memory(bytes.as_slice())
        .map_err(|err| format!("decode template icon: {err}"))?
        .to_rgba8();
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
}

fn client() -> Option<SummaryClient> {
    let token = getnotic_engine::secrets::getnotic_token()?;
    Some(SummaryClient::new(
        &getnotic_core::config::Config::global().base_url(),
        &token,
    ))
}

fn language_label(code: &str) -> &'static str {
    LANGUAGES
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, label)| getnotic_i18n::tr(label))
        .unwrap_or_else(|| getnotic_i18n::tr(LANGUAGES[0].1))
}

impl MeetingsPage {
    fn load_template_icons(
        &mut self,
        templates: &[SummaryTemplate],
        groups: &[SummaryGroup],
        cx: &mut Context<Self>,
    ) {
        let urls: Vec<String> = templates
            .iter()
            .filter_map(|template| {
                template.icon_url().map(str::to_string).or_else(|| {
                    groups
                        .iter()
                        .find(|group| group.id == self.manual.group)?
                        .image_url
                        .clone()
                })
            })
            .map(|url| icon_url(&url))
            .filter(|url| !self.manual.icon_images.contains_key(url))
            .collect();
        if urls.is_empty() {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    urls.into_iter()
                        .filter_map(|url| fetch_icon(&url).ok().map(|image| (url, image)))
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.manual.icon_images.extend(loaded);
                cx.notify();
            });
        });
        self.manual._icon_task = Some(task);
    }

    /// The last 手动总结 error, shown above the summary once the dialog closed.
    pub(super) fn manual_error(&self) -> Option<String> {
        self.manual.error.clone()
    }

    /// Loads the template groups and the first group's templates once per
    /// official meeting.
    pub(super) fn load_manual_summary(&mut self, server_id: &str, cx: &mut Context<Self>) {
        if self.manual.meeting.as_deref() == Some(server_id) {
            return;
        }
        let Some(client) = client() else { return };
        let summary_language = self.data.read(cx).settings.summary_language.clone();
        let summary_language = if summary_language.is_empty() || summary_language == "match" {
            "zh".to_string()
        } else if summary_language == "zh-CN" || summary_language == "zh-Hans" {
            "zh".to_string()
        } else {
            summary_language
        };
        let accept_language = if getnotic_i18n::current().code.starts_with("zh") {
            "zh-CN"
        } else {
            "en-US"
        };
        self.manual = Manual {
            meeting: Some(server_id.to_string()),
            language: summary_language,
            loading: true,
            ..Manual::default()
        };
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let groups = ordered_groups(&client.groups_for_language(accept_language)?);
                    // The first group with a visible template, as the web page picks it.
                    for group in &groups {
                        let Some(id) = group.id else { continue };
                        let templates = client.templates_for_language(id, accept_language)?;
                        if first_template(&templates).is_some() {
                            return Ok((groups.clone(), Some(id), templates));
                        }
                    }
                    Ok((groups, None, Vec::new()))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.manual.loading = false;
                match result {
                    Ok((groups, group, templates)) => {
                        this.manual.template = first_template(&templates);
                        this.manual.groups = groups;
                        this.manual.group = group;
                        this.manual.templates = templates;
                        let templates = this.manual.templates.clone();
                        let groups = this.manual.groups.clone();
                        this.load_template_icons(&templates, &groups, cx);
                    }
                    Err(err) => {
                        let err: getnotic_ai::getnotic_summary::ApiError = err;
                        this.manual.error = Some(getnotic_i18n::format(
                            "Template loading failed: {0}",
                            &[("0", err.message)],
                        ));
                    }
                }
                cx.notify();
            });
        });
        self.manual._task = Some(task);
    }

    fn select_summary_group(&mut self, group: i64, cx: &mut Context<Self>) {
        if self.manual.group == Some(group) {
            return;
        }
        let Some(client) = client() else { return };
        self.manual.group = Some(group);
        self.manual.templates.clear();
        self.manual.template = None;
        self.manual.loading = true;
        self.manual.error = None;
        let accept_language = if getnotic_i18n::current().code.starts_with("zh") {
            "zh-CN"
        } else {
            "en-US"
        };
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.templates_for_language(group, accept_language) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.manual.group != Some(group) {
                    return;
                }
                this.manual.loading = false;
                match result {
                    Ok(templates) => {
                        this.manual.template = first_template(&templates);
                        this.manual.templates = templates;
                        let templates = this.manual.templates.clone();
                        let groups = this.manual.groups.clone();
                        this.load_template_icons(&templates, &groups, cx);
                    }
                    Err(err) => {
                        this.manual.error = Some(getnotic_i18n::format(
                            "Template loading failed: {0}",
                            &[("0", err.message)],
                        ))
                    }
                }
                cx.notify();
            });
        });
        self.manual._task = Some(task);
        cx.notify();
    }

    /// Submits the chosen template, then shows the new summary and rebuilds
    /// the mind map from it.
    fn generate_manual_summary(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(id), Some(template), Some(client)) =
            (self.manual.meeting.clone(), self.manual.template, client())
        else {
            self.manual.error =
                Some(getnotic_i18n::tr("No summary templates are available").into());
            cx.notify();
            return false;
        };
        if matches!(self.official.summary, Load::Loading) {
            self.manual.error = Some(
                getnotic_i18n::tr("The automatic summary is still generating. Please wait.").into(),
            );
            cx.notify();
            return false;
        }
        let regenerate = matches!(self.official.summary, Load::Ready(_));
        let language = self.manual.language.clone();
        let local = self.official.meeting;
        log::info!(
            "manual summary submit: meeting={} template={} language={} regenerate={}",
            id,
            template,
            language,
            regenerate
        );
        self.manual.submitting = true;
        self.manual.error = None;
        self.official.summary = Load::Loading;
        self.official.mindmap = Load::Loading;
        self.official.mindmap_graph = None;
        self.update_find_matches();
        let task = cx.spawn(async move |this, cx| {
            let summary = {
                let (client, id) = (client.clone(), id.clone());
                cx.background_executor()
                    .spawn(async move {
                        client.submit(&id, template, &language, regenerate)?;
                        let result = client.download(&id);
                        log::info!(
                            "manual summary download: meeting={} language={} result={}",
                            id,
                            language,
                            result
                                .as_ref()
                                .map(|summary| summary.is_some())
                                .unwrap_or(false)
                        );
                        result
                    })
                    .await
            };
            let ready = matches!(&summary, Ok(Some(m)) if !m.trim().is_empty());
            let _ = this.update(cx, |this, cx| {
                if this.official.meeting != local {
                    return;
                }
                this.manual.submitting = false;
                match summary {
                    Ok(Some(markdown)) if !markdown.trim().is_empty() => {
                        this.official.summary = Load::Ready(markdown)
                    }
                    Ok(_) => this.official.summary = Load::Empty,
                    Err(err) => {
                        this.official.summary = Load::Failed(err.message);
                    }
                }
                if !ready {
                    this.official.mindmap = Load::Empty;
                }
                this.update_find_matches();
                cx.notify();
            });
            if !ready {
                return;
            }
            // A new summary makes the old mind map stale: generate it again.
            let mindmap = cx
                .background_executor()
                .spawn(async move {
                    let markdown = client.generate_mindmap(&id)?;
                    getnotic_ai::getnotic_summary::parse_mindmap(&markdown).map_err(|err| {
                        getnotic_ai::getnotic_summary::ApiError {
                            status: None,
                            message: err.to_string(),
                        }
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.official.meeting != local {
                    return;
                }
                this.official.mindmap = match mindmap {
                    Ok(node) if node.text.is_empty() && node.children.is_empty() => Load::Empty,
                    Ok(node) => {
                        this.official.mindmap_graph = Some(super::mindmap::build(&node, cx));
                        Load::Ready(node)
                    }
                    Err(err) => Load::Failed(err.message),
                };
                cx.notify();
            });
        });
        self.manual._task = Some(task);
        cx.notify();
        true
    }

    /// Whether ⋯ → 生成总结 / 重新生成总结 can be chosen: an official meeting
    /// whose summary is not being written.
    pub(super) fn can_open_summary_dialog(&self) -> bool {
        self.manual.meeting.is_some()
            && !self.manual.submitting
            && !matches!(self.official.summary, Load::Loading)
    }

    /// ⋯ menu label: 重新生成总结 once the meeting has a summary.
    pub(super) fn summary_menu_label(&self) -> &'static str {
        if matches!(self.official.summary, Load::Ready(_)) {
            getnotic_i18n::tr("Regenerate summary\u{2026}")
        } else {
            getnotic_i18n::tr("Generate summary\u{2026}")
        }
    }

    /// ⋯ → 生成总结: opens the template dialog, as the web page's menu does.
    pub(super) fn open_summary_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_open_summary_dialog() {
            return;
        }
        self.manual.error = None;
        let page = cx.entity();
        open_template_dialog(page, window, cx);
    }
}

/// The web page's template dialog: header, group tabs, template cards, and a
/// footer with the language and 生成总结. It reads the page on every render,
/// so picking a group or template updates it in place.
fn open_template_dialog(page: Entity<MeetingsPage>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, cx| {
        let e = echo::echo(cx);
        let (
            has_summary,
            busy,
            groups,
            group,
            templates,
            template,
            language,
            loading,
            error,
            icon_images,
        ) = {
            let this = page.read(cx);
            let manual = &this.manual;
            (
                matches!(this.official.summary, Load::Ready(_)),
                manual.submitting,
                manual.groups.clone(),
                manual.group,
                manual.templates.clone(),
                manual.template,
                manual.language.clone(),
                manual.loading,
                manual.error.clone(),
                manual.icon_images.clone(),
            )
        };

        let header =
            h_flex()
                .gap(px(12.))
                .items_center()
                .child(
                    div()
                        .size(px(36.))
                        .flex_none()
                        .rounded(px(10.))
                        .bg(e.accent.opacity(0.12))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::ui::icon(Ico::Sparkles, px(18.), e.accent)),
                )
                .child(
                    v_flex()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(e.text)
                                .child(if has_summary {
                                    getnotic_i18n::tr("Choose a template to regenerate the summary")
                                } else {
                                    getnotic_i18n::tr("Choose a summary template")
                                }),
                        )
                        .child(div().text_size(px(12.)).text_color(e.muted).child(
                            if has_summary {
                                getnotic_i18n::tr("Choose a template and language to regenerate the summary from this transcript.")
                            } else {
                                getnotic_i18n::tr("Choose a template and language to generate a summary from this transcript.")
                            },
                        )),
                );

        // A segmented well, like the meeting tabs in the page header.
        let tabs = h_flex()
            .p(px(3.))
            .gap(px(2.))
            .rounded(px(9.))
            .bg(e.well)
            .border_1()
            .border_color(e.border)
            .flex_wrap()
            .children(groups.iter().filter_map(|g| {
                let id = g.id?;
                let selected = Some(id) == group;
                let page = page.clone();
                let name = if g.name.trim().is_empty() {
                    getnotic_i18n::tr("Untitled").to_string()
                } else {
                    g.name.clone()
                };
                Some(
                    div()
                        .id(("summary-group-tab", id as u64))
                        .px(px(12.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .text_size(px(12.))
                        .cursor_pointer()
                        .when(selected, |this| {
                            this.bg(e.card)
                                .shadow_sm()
                                .text_color(e.text)
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!selected, |this| {
                            this.text_color(e.secondary)
                                .font_weight(FontWeight::MEDIUM)
                                .hover(move |s| s.text_color(e.text))
                        })
                        .child(name)
                        .on_click(move |_, _, cx| {
                            page.update(cx, |this, cx| this.select_summary_group(id, cx));
                        }),
                )
            }));

        let body: AnyElement = if loading {
            div()
                .py(px(32.))
                .text_size(px(12.))
                .text_color(e.muted)
                .child(getnotic_i18n::tr("Loading templates\u{2026}"))
                .into_any_element()
        } else if templates
            .iter()
            .all(|t| t.id.is_none() || t.visible == Some(false))
        {
            div()
                .py(px(32.))
                .text_size(px(12.))
                .text_color(e.muted)
                .child(error.clone().unwrap_or_else(|| getnotic_i18n::tr("No templates available").into()))
                .into_any_element()
        } else {
            h_flex()
                .flex_wrap()
                .gap(px(10.))
                .children(
                    templates
                        .iter()
                        .filter(|t| t.visible != Some(false))
                        .filter_map(|t| {
                            let id = t.id?;
                            let selected = Some(id) == template;
                            let page = page.clone();
                            let name = if t.name.trim().is_empty() {
                                getnotic_i18n::tr("Untitled template").to_string()
                            } else {
                                t.name.clone()
                            };
                            let icon_source = t.icon_url().map(str::to_string).or_else(|| {
                                groups
                                    .iter()
                                    .find(|g| g.id == group)
                                    .and_then(|g| g.image_url.as_deref())
                                    .map(str::to_string)
                            });
                            let cached_icon = icon_source
                                .as_deref()
                                .map(icon_url)
                                .and_then(|url| icon_images.get(&url).cloned());
                            let has_icon = cached_icon.is_some();
                            Some(
                                h_flex()
                                    .id(("summary-template-card", id as u64))
                                    .w(px(184.))
                                    .flex_none()
                                    .h(px(64.))
                                    .gap(px(8.))
                                    .items_center()
                                    .p(px(12.))
                                    .rounded(px(10.))
                                    .border_1()
                                    .cursor_pointer()
                                    .when(selected, |this| {
                                        this.border_color(e.accent).bg(e.accent.opacity(0.08))
                                    })
                                    .when(!selected, |this| {
                                        this.border_color(e.border)
                                            .bg(e.card)
                                            .hover(move |s| s.border_color(e.muted))
                                    })
                                    .child(
                                        div()
                                            .size(px(26.))
                                            .rounded(px(7.))
                                            .bg(if selected {
                                                e.accent.opacity(0.16)
                                            } else {
                                                e.well
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when_some(cached_icon, |this, image| {
                                                this.child(img(image).size(px(16.)))
                                            })
                                            .when(!has_icon, |this| {
                                                this.child(crate::ui::icon(
                                                    Ico::FileText,
                                                    px(14.),
                                                    if selected { e.accent } else { e.secondary },
                                                ))
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(e.text)
                                            .child(name),
                                    )
                                    .when(selected, |this| {
                                        this.child(crate::ui::icon(
                                            Ico::CircleCheck,
                                            px(16.),
                                            e.accent,
                                        ))
                                    })
                                    .on_click(move |_, _, cx| {
                                        page.update(cx, |this, cx| {
                                            this.manual.template = Some(id);
                                            this.manual.error = None;
                                            cx.notify();
                                        });
                                    }),
                            )
                        }),
                )
                .into_any_element()
        };

        let language_page = page.clone();
        let current_language = language.clone();
        let language_button = Button::new("summary-language")
            .outline()
            .small()
            .label(language_label(&language).to_string())
            .icon(Icon::new(Ico::Languages))
            .disabled(busy)
            .dropdown_menu(move |mut menu, _, _| {
                for (code, label) in LANGUAGES {
                    let page = language_page.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(code == current_language)
                            .on_click(move |_, _, cx| {
                                page.update(cx, |this, cx| {
                                    this.manual.language = code.into();
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu.max_h(px(360.)).scrollable(true)
            });

        let submit_page = page.clone();
        let submit = Button::new("summary-submit")
            .primary()
            .icon(Icon::new(Ico::Sparkles))
            .label(if busy {
                getnotic_i18n::tr("Generating, about 1\u{2013}2 minutes")
            } else if has_summary {
                getnotic_i18n::tr("Regenerate summary")
            } else {
                getnotic_i18n::tr("Generate summary")
            })
            .disabled(busy || loading || template.is_none())
            .on_click(move |_, window, cx| {
                let started = submit_page.update(cx, |this, cx| this.generate_manual_summary(cx));
                if started {
                    window.close_dialog(cx);
                }
            });

        dialog
            .w(px(640.))
            .title(header)
            .child(
                v_flex()
                    .gap(px(14.))
                    .pt(px(4.))
                    .child(h_flex().child(tabs))
                    .child(
                        div()
                            .id("summary-template-scroll")
                            .max_h(px(360.))
                            .overflow_y_scroll()
                            .child(body),
                    )
                    .when_some(error.filter(|_| !loading), |this, text| {
                        this.child(
                            h_flex()
                                .gap(px(6.))
                                .items_center()
                                .text_size(px(12.))
                                .text_color(e.recording)
                                .child(crate::ui::icon(Ico::TriangleAlert, px(13.), e.recording))
                                .child(text),
                        )
                    }),
            )
            .footer(
                h_flex()
                    .w_full()
                    .pt(px(12.))
                    .border_t_1()
                    .border_color(e.border)
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(e.muted)
                            .child(getnotic_i18n::tr("Summary language")),
                    )
                    .child(language_button)
                    .child(div().flex_1())
                    .child(submit),
            )
    });
}
