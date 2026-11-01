//! 手动总结 for an official meeting, as the web meeting page does it
//! (`useMeetingSummaryGenerate.ts`, `MeetingRightClassnotesTab.ts`): a
//! dialog with the template groups as tabs, the group's templates as cards
//! and the summary language, then 生成总结 submits (`/api2/summary/submit`),
//! downloads the new summary and rebuilds the mind map from it.
//!
//! The dialog is GPUI Kit's `open_dialog`, which every desktop platform has.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Task, Window, div, px,
};
use getnotic_ai::getnotic_summary::{
    SummaryClient, SummaryGroup, SummaryTemplate, first_template, ordered_groups,
};

use super::MeetingsPage;
use super::official::Load;
use crate::i18n::h_flex;
use crate::ui::{Ico, echo};

/// The summary languages the dialog offers (code, label); `zh-CN` first, as
/// the web page defaults to it.
/// Summary content languages (not the interface language).
const LANGUAGES: [(&str, &str); 24] = [
    ("en", "English"),
    ("zh", "中文"),
    ("zh-Hant", "繁體中文"),
    ("yue", "粵語"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("es", "Español"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("pt", "Português"),
    ("pt-PT", "Português (Portugal)"),
    ("ru", "Русский"),
    ("ar", "العربية"),
    ("hi", "हिन्दी"),
    ("it", "Italiano"),
    ("nl", "Nederlands"),
    ("tr", "Türkçe"),
    ("pl", "Polski"),
    ("sv", "Svenska"),
    ("da", "Dansk"),
    ("no", "Norsk"),
    ("nn", "Nynorsk"),
    ("th", "ไทย"),
    ("vi", "Tiếng Việt"),
];

#[derive(Default)]
pub(crate) struct Manual {
    /// The server meeting the picker belongs to.
    meeting: Option<String>,
    groups: Vec<SummaryGroup>,
    templates: Vec<SummaryTemplate>,
    group: Option<i64>,
    template: Option<i64>,
    /// Summary language code; empty means `zh-CN`.
    language: String,
    loading: bool,
    submitting: bool,
    error: Option<String>,
    _task: Option<Task<()>>,
}

fn client() -> Option<SummaryClient> {
    let token = getnotic_engine::secrets::getnotic_token()?;
    Some(SummaryClient::new(&getnotic_core::config::Config::global().base_url(), &token))
}

fn language_label(code: &str) -> &'static str {
    LANGUAGES
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, label)| *label)
        .unwrap_or(LANGUAGES[0].1)
}

fn localized_template_text(text: &str) -> String {
    if !getnotic_i18n::current().code.starts_with("zh") {
        return text.to_string();
    }
    let lower = text.trim().to_ascii_lowercase();
    match lower.as_str() {
        "meeting summary" | "meeting notes" | "general meeting" => "会议总结".into(),
        "lecture notes" | "lecture summary" => "课堂笔记".into(),
        "study guide" => "学习指南".into(),
        "podcast summary" | "podcast notes" => "播客总结".into(),
        "freeform" | "custom" => "自定义".into(),
        _ if lower.contains("meeting") => "会议总结".into(),
        _ if lower.contains("lecture") => "课堂笔记".into(),
        _ if lower.contains("study") => "学习指南".into(),
        _ if lower.contains("podcast") => "播客总结".into(),
        _ => text.to_string(),
    }
}

impl MeetingsPage {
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
        let summary_language = self
            .data
            .read(cx)
            .settings
            .summary_language
            .clone();
        let summary_language = if summary_language.is_empty() || summary_language == "match" {
            "zh".to_string()
        } else if summary_language == "zh-CN" || summary_language == "zh-Hans" {
            "zh".to_string()
        } else {
            summary_language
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
                    let groups = ordered_groups(&client.groups()?);
                    // The first group with a visible template, as the web page picks it.
                    for group in &groups {
                        let Some(id) = group.id else { continue };
                        let templates = client.templates(id)?;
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
                    }
                    Err(err) => {
                        let err: getnotic_ai::getnotic_summary::ApiError = err;
                        this.manual.error = Some(format!("模板加载失败：{}", err.message));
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
        let task = cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.templates(group) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.manual.group != Some(group) {
                    return;
                }
                this.manual.loading = false;
                match result {
                    Ok(templates) => {
                        this.manual.template = first_template(&templates);
                        this.manual.templates = templates;
                    }
                    Err(err) => this.manual.error = Some(format!("模板加载失败：{}", err.message)),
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
            self.manual.error = Some("没有可用的总结模板".into());
            cx.notify();
            return false;
        };
        if matches!(self.official.summary, Load::Loading) {
            self.manual.error = Some("自动总结正在生成，请稍候".into());
            cx.notify();
            return false;
        }
        let regenerate = matches!(self.official.summary, Load::Ready(_));
        let language = self.manual.language.clone();
        let local = self.official.meeting;
        self.manual.submitting = true;
        self.manual.error = None;
        self.official.summary = Load::Loading;
        self.official.mindmap = Load::Loading;
        self.official.mindmap_graph = None;
        let task = cx.spawn(async move |this, cx| {
            let summary = {
                let (client, id) = (client.clone(), id.clone());
                cx.background_executor()
                    .spawn(async move {
                        client.submit(&id, template, &language, regenerate)?;
                        client.download(&id)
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
                        this.manual.error = Some(format!("总结生成失败：{}", err.message));
                        this.official.summary = Load::Failed(err.message);
                    }
                }
                if !ready {
                    this.official.mindmap = Load::Empty;
                }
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
                        getnotic_ai::getnotic_summary::ApiError { status: None, message: err.to_string() }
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
        if matches!(self.official.summary, Load::Ready(_)) { "重新生成总结…" } else { "生成总结…" }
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
        let (has_summary, busy, groups, group, templates, template, language, loading, error) = {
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
            )
        };

        let header = h_flex()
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
                            .child(if has_summary { "选择重新生成模板" } else { "选择总结模板" }),
                    )
                    .child(div().text_size(px(12.)).text_color(e.muted).child(if has_summary {
                        "选择模板和语言后，系统会基于当前转录重新生成总结。"
                    } else {
                        "选择模板和语言后，系统会基于当前转录生成总结。"
                    })),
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
            let name = if g.name.trim().is_empty() { "未命名".to_string() } else { localized_template_text(&g.name) };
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
            div().py(px(32.)).text_size(px(12.)).text_color(e.muted).child("正在加载模板...").into_any_element()
        } else if templates.iter().all(|t| t.id.is_none() || t.visible == Some(false)) {
            div()
                .py(px(32.))
                .text_size(px(12.))
                .text_color(e.muted)
                .child(error.clone().unwrap_or_else(|| "暂无可用模板".into()))
                .into_any_element()
        } else {
            h_flex()
                .flex_wrap()
                .gap(px(10.))
                .children(templates.iter().filter(|t| t.visible != Some(false)).filter_map(|t| {
                    let id = t.id?;
                    let selected = Some(id) == template;
                    let page = page.clone();
                    let blurb = t.blurb();
                    let name = if t.name.trim().is_empty() { "未命名模板".to_string() } else { localized_template_text(&t.name) };
                    let blurb = localized_template_text(&blurb);
                    Some(
                        v_flex()
                            .id(("summary-template-card", id as u64))
                            .w(px(184.))
                            .min_h(px(112.))
                            .gap(px(8.))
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
                                h_flex()
                                    .items_center()
                                    .child(
                                        div()
                                            .size(px(26.))
                                            .rounded(px(7.))
                                            .bg(if selected { e.accent.opacity(0.16) } else { e.well })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(crate::ui::icon(
                                                Ico::FileText,
                                                px(14.),
                                                if selected { e.accent } else { e.secondary },
                                            )),
                                    )
                                    .child(div().flex_1())
                                    .when(selected, |this| {
                                        this.child(crate::ui::icon(Ico::CircleCheck, px(16.), e.accent))
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(e.text)
                                    .child(name),
                            )
                            .when(!blurb.is_empty(), |this| {
                                this.child(
                                    div()
                                        .text_size(px(11.))
                                        .line_height(px(16.))
                                        .text_color(e.muted)
                                        .child(blurb.split_whitespace().collect::<Vec<_>>().join(" ")),
                                )
                            })
                            .on_click(move |_, _, cx| {
                                page.update(cx, |this, cx| {
                                    this.manual.template = Some(id);
                                    this.manual.error = None;
                                    cx.notify();
                                });
                            }),
                    )
                }))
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
                    menu = menu.item(PopupMenuItem::new(label).checked(code == current_language).on_click(
                        move |_, _, cx| {
                            page.update(cx, |this, cx| {
                                this.manual.language = code.into();
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            });

        let submit_page = page.clone();
        let submit = Button::new("summary-submit")
            .primary()
            .icon(Icon::new(Ico::Sparkles))
            .label(if busy {
                "生成中，预计1-2分钟"
            } else if has_summary {
                "重新生成总结"
            } else {
                "生成总结"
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
                    .child(div().id("summary-template-scroll").max_h(px(360.)).overflow_y_scroll().child(body))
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
                    .child(div().text_size(px(12.)).text_color(e.muted).child("总结语言"))
                    .child(language_button)
                    .child(div().flex_1())
                    .child(submit),
            )
    });
}
