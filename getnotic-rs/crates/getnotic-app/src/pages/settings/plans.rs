//! Think on a ChatGPT or Claude plan (`SubscriptionPlanSetupView.swift`):
//! the account, shown under Settings → Models. Choosing a plan model in the
//! Ask composer authorizes its context; signing in alone never sends context.
//!
//! Also the OpenRouter provider data policy and the Anthropic API note shown
//! with the OpenAI-compatible connection (`ModelConnectionsView.swift`).

use std::path::PathBuf;

use crate::i18n::h_flex;
use getnotic_ai::plans::claude::{self, AuthStatus};
use getnotic_core::settings::{OpenRouterDataPolicy, SubscriptionPlan};
use gpui_kit::component::button::Button;
use gpui_kit::component::{Sizable as _, WindowExt as _, v_flex};
use gpui_kit::{
    App, Context, Div, Entity, ParentElement as _, SharedString, Styled as _, Window, div, px,
};

use super::SettingsPage;
use crate::state::AppData;
use crate::theme::{LbThemeExt as _, ty};
use crate::ui::{self, Ico, settings_row};

const CLAUDE_MODELS: [(&str, &str); 5] = [
    ("", "Claude Code default"),
    ("fable", "Fable"),
    ("opus", "Opus"),
    ("sonnet", "Sonnet"),
    ("haiku", "Haiku"),
];

/// Claude Code's aliases, which follow the newest model of each family.
/// What the plan forms know about the accounts. Filled in the background.
#[derive(Default)]
pub struct PlansState {
    claude_checking: bool,
    claude_checked: bool,
    claude_executable: Option<PathBuf>,
    claude_auth: Option<AuthStatus>,
    claude_configured: bool,
    claude_error: Option<String>,
    codex_checking: bool,
    codex_checked: bool,
    codex_executable: Option<PathBuf>,
    codex_auth: Option<Result<getnotic_ai::plans::codex::AuthStatus, String>>,
    codex_configured: bool,
    codex_error: Option<String>,
}

fn error_text(err: &anyhow::Error) -> String {
    format!("{err:#}")
}

impl SettingsPage {
    pub(super) fn codex_form(&mut self, for_ask: bool, cx: &mut Context<Self>) -> Div {
        if !self.models.plans.codex_checked {
            self.check_codex(cx);
        }
        let page = cx.entity();
        let plans = &self.models.plans;
        let lb = cx.lb().clone();
        let provider = getnotic_ai::plans::codex::provider();
        let mut body = v_flex().gap(px(10.)).child(settings_row::help(
            getnotic_i18n::tr(
                "Runs your installed Codex CLI. A complete user-level configuration is used before Codex login; GetNotic never sees your credentials.",
            ),
            cx,
        ));
        let status = if plans.codex_checking {
            settings_row::help(getnotic_i18n::tr("Checking Codex CLI…"), cx)
        } else if plans.codex_executable.is_none() {
            warning(
                getnotic_i18n::tr("Codex CLI isn't installed on this PC."),
                cx,
            )
        } else if plans
            .codex_auth
            .as_ref()
            .is_some_and(|status| status.as_ref().is_ok_and(|s| s.logged_in))
        {
            h_flex()
                .gap(px(8.))
                .items_center()
                .child(ui::icon(Ico::CircleCheck, px(14.), lb.success_text))
                .child(
                    div()
                        .text_size(ty::BODY)
                        .text_color(lb.text)
                        .child(getnotic_i18n::tr("Signed in to Codex CLI")),
                )
        } else {
            warning(
                getnotic_i18n::tr("Codex CLI isn't signed in. Run codex login in a terminal."),
                cx,
            )
        };
        body = body.child(labelled(getnotic_i18n::tr("Account"), status, cx));
        let configuration = if plans.codex_configured {
            h_flex()
                .gap(px(8.))
                .items_center()
                .child(ui::icon(Ico::CircleCheck, px(14.), lb.success_text))
                .child(settings_row::help(
                    getnotic_i18n::tr(
                        "Codex configuration is ready and takes priority over login.",
                    ),
                    cx,
                ))
        } else {
            settings_row::help(
                getnotic_i18n::tr(
                    "No complete Codex configuration; GetNotic will use Codex CLI login.",
                ),
                cx,
            )
        };
        body = body.child(labelled(
            getnotic_i18n::tr("Configuration"),
            configuration,
            cx,
        ));
        if let Some(executable) = &plans.codex_executable {
            body = body.child(settings_row::help(executable.display().to_string(), cx));
        }
        if !for_ask {
            let settings = self.data.read(cx).settings.clone();
            let selected = if settings.codex_model.trim().is_empty() {
                getnotic_ai::plans::codex::provider()
                    .map(|provider| provider.model)
                    .unwrap_or_default()
            } else {
                settings.codex_model.clone()
            };
            let mut choices = getnotic_ai::plans::codex::models()
                .map(|models| {
                    models
                        .iter()
                        .map(|model| (model.slug.clone(), model.display_name.clone()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if !selected.is_empty() && !choices.iter().any(|(model, _)| model == &selected) {
                choices.push((selected.clone(), selected.clone()));
            }
            let current_name = choices
                .iter()
                .find(|(model, _)| model == &selected)
                .map(|(_, name)| name.clone())
                .unwrap_or_else(|| getnotic_i18n::tr("Codex CLI default").to_string());
            let model_ids = choices
                .iter()
                .map(|(model, _)| model.clone())
                .collect::<Vec<_>>();
            let model_data = self.data.clone();
            body = body.child(labelled(
                getnotic_i18n::tr("Model"),
                settings_row::picker(
                    "settings-codex-think-model",
                    current_name,
                    choices
                        .iter()
                        .map(|(model, name)| (SharedString::from(name.clone()), model == &selected))
                        .collect(),
                    move |index, _, cx| {
                        if let Some(selected) = model_ids.get(index).cloned() {
                            model_data.update(cx, |data, cx| {
                                data.update_settings(|settings| settings.codex_model = selected, cx)
                            });
                        }
                    },
                ),
                cx,
            ));
        }
        match provider {
            Ok(provider) => {
                if let Some(url) = provider.base_url.filter(|url| !url.trim().is_empty()) {
                    body = body.child(
                        div()
                            .min_w_0()
                            .text_size(ty::BODY)
                            .text_color(lb.text_secondary)
                            .child(url),
                    );
                }
            }
            Err(error) => body = body.child(warning(error.to_string(), cx)),
        }
        if let Some(Err(error)) = &plans.codex_auth {
            body = body.child(warning(error.clone(), cx));
        }
        if let Some(error) = &plans.codex_error {
            body = body.child(warning(error.clone(), cx));
        }
        body.child(
            h_flex().child(
                Button::new("settings-codex-check")
                    .outline()
                    .small()
                    .label(getnotic_i18n::tr("Check again"))
                    .on_click(move |_, _, cx| page.update(cx, |page, cx| page.check_codex(cx))),
            ),
        )
    }

    fn check_codex(&mut self, cx: &mut Context<Self>) {
        if self.models.plans.codex_checking {
            return;
        }
        self.models.plans.codex_checking = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (executable, auth, configured) = smol::unblock(|| {
                let executable = getnotic_ai::plans::codex::locate();
                let auth = match executable.as_deref() {
                    Some(executable) => Some(
                        getnotic_ai::plans::codex::auth_status(executable)
                            .map_err(|err| error_text(&err)),
                    ),
                    None => None,
                };
                let configured =
                    getnotic_ai::plans::codex::provider().is_ok_and(|provider| provider.configured);
                (executable, auth, configured)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.models.plans.codex_checking = false;
                this.models.plans.codex_checked = true;
                this.models.plans.codex_executable = executable;
                this.models.plans.codex_auth = auth;
                this.models.plans.codex_configured = configured;
                cx.notify();
            });
        })
        .detach();
    }

    // ------------------------------------------------------------- Claude

    fn check_claude(&mut self, refresh: bool, cx: &mut Context<Self>) {
        let plans = &mut self.models.plans;
        if plans.claude_checking {
            return;
        }
        plans.claude_checking = true;
        plans.claude_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (executable, auth, configured) = smol::unblock(move || {
                let Some(executable) = claude::locate(refresh) else {
                    return (None, None, claude::user_configured());
                };
                let auth = claude::auth_status(&executable).map_err(|e| error_text(&e));
                (Some(executable), Some(auth), claude::user_configured())
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                let plans = &mut this.models.plans;
                plans.claude_checking = false;
                plans.claude_checked = true;
                plans.claude_executable = executable;
                plans.claude_configured = configured;
                match auth {
                    Some(Ok(auth)) => plans.claude_auth = Some(auth),
                    Some(Err(err)) => {
                        plans.claude_auth = None;
                        plans.claude_error = Some(err);
                    }
                    None => plans.claude_auth = None,
                }
                cx.notify();
            });
        })
        .detach();
    }

    // -------------------------------------------------------------- forms

    /// The account details for one plan.
    pub(super) fn plan_form(&mut self, plan: SubscriptionPlan, cx: &mut Context<Self>) -> Div {
        match plan {
            SubscriptionPlan::Claude => {
                if !self.models.plans.claude_checked {
                    self.check_claude(false, cx);
                }
            }
        }
        let account = self.claude_account(cx);
        v_flex().w_full().gap(px(14.)).child(account)
    }

    fn claude_account(&mut self, cx: &mut Context<Self>) -> Div {
        let lb = cx.lb().clone();
        let page = cx.entity();
        let plans = &self.models.plans;
        let settings = self.data.read(cx).settings.clone();
        let check_again = |id: &'static str, page: Entity<SettingsPage>| {
            Button::new(id)
                .outline()
                .small()
                .label(getnotic_i18n::tr("Check again"))
                .on_click(move |_, _, cx| page.update(cx, |page, cx| page.check_claude(true, cx)))
        };
        let status: Div = if plans.claude_checking || !plans.claude_checked {
            settings_row::help(getnotic_i18n::tr("Looking for Claude Code…"), cx)
        } else if plans.claude_executable.is_none() {
            warning(
                getnotic_i18n::tr("Claude Code isn't installed on this PC."),
                cx,
            )
        } else if plans
            .claude_auth
            .as_ref()
            .is_some_and(|status| status.logged_in)
        {
            h_flex()
                .gap(px(8.))
                .items_center()
                .child(ui::icon(Ico::CircleCheck, px(14.), lb.success_text))
                .child(
                    div()
                        .text_size(ty::BODY)
                        .text_color(lb.text)
                        .child(getnotic_i18n::tr("Signed in to Claude Code")),
                )
        } else {
            v_flex()
                .gap(px(8.))
                .child(warning(getnotic_i18n::tr("Claude Code isn't signed in."), cx))
                .child(settings_row::help(
                    getnotic_i18n::tr("Run claude in a terminal and sign in with your Claude account. Then check again."),
                    cx,
                ))
        };
        let mut body = v_flex()
            .gap(px(10.))
            .child(settings_row::help(
                getnotic_i18n::tr("Runs your own Claude Code with its tools turned off. A complete user-level configuration is used before Claude Code login; GetNotic never sees your credentials."),
                cx,
            ))
            .child(labelled(getnotic_i18n::tr("Account"), status, cx));
        let configuration = if plans.claude_configured {
            h_flex()
                .gap(px(8.))
                .items_center()
                .child(ui::icon(Ico::CircleCheck, px(14.), lb.success_text))
                .child(settings_row::help(
                    getnotic_i18n::tr(
                        "Claude configuration is ready and takes priority over login.",
                    ),
                    cx,
                ))
        } else {
            settings_row::help(
                getnotic_i18n::tr(
                    "No complete Claude configuration; GetNotic will use Claude Code login.",
                ),
                cx,
            )
        };
        body = body.child(labelled(
            getnotic_i18n::tr("Configuration"),
            configuration,
            cx,
        ));
        if let Some(executable) = &plans.claude_executable {
            body = body.child(settings_row::help(executable.display().to_string(), cx));
        }
        let selected = settings.claude_plan_model.trim().to_string();
        let mut model_ids = CLAUDE_MODELS
            .iter()
            .map(|(id, _)| (*id).to_string())
            .collect::<Vec<_>>();
        let mut model_choices = CLAUDE_MODELS
            .iter()
            .map(|(id, name)| (SharedString::from(getnotic_i18n::tr(name)), *id == selected))
            .collect::<Vec<_>>();
        if !selected.is_empty() && !model_ids.iter().any(|id| id == &selected) {
            model_ids.push(selected.clone());
            model_choices.push((selected.clone().into(), true));
        }
        let current_model = CLAUDE_MODELS
            .iter()
            .find(|(id, _)| *id == selected)
            .map(|(_, name)| getnotic_i18n::tr(name).to_string())
            .unwrap_or_else(|| selected.clone());
        let model_data = self.data.clone();
        body = body.child(labelled(
            getnotic_i18n::tr("Model"),
            settings_row::picker(
                "settings-claude-model",
                current_model,
                model_choices,
                move |index, _, cx| {
                    if let Some(model) = model_ids.get(index).cloned() {
                        model_data.update(cx, |data, cx| {
                            data.update_settings(|settings| settings.claude_plan_model = model, cx)
                        });
                    }
                },
            ),
            cx,
        ));
        if let Some(error) = &self.models.plans.claude_error {
            body = body.child(warning(error.clone(), cx));
        }
        let mut actions = h_flex().gap(px(12.)).items_center();
        if plans.claude_checked && plans.claude_executable.is_none() {
            actions = actions.child(settings_row::link_button(
                "settings-claude-install",
                getnotic_i18n::tr("How to install Claude Code"),
                |_, _| {
                    let _ = getnotic_platform::open_url(claude::SETUP_URL);
                },
                cx,
            ));
        }
        body.child(actions.child(check_again("settings-claude-check", page)))
    }
}

fn labelled(title: &'static str, content: impl gpui_kit::IntoElement, cx: &App) -> Div {
    h_flex()
        .gap(px(16.))
        .items_start()
        .child(
            div()
                .w(px(80.))
                .flex_none()
                .text_size(ty::BODY)
                .text_color(cx.lb().text_secondary)
                .child(title),
        )
        .child(div().flex_1().min_w_0().child(content))
}

fn warning(text: impl Into<SharedString>, cx: &App) -> Div {
    let lb = cx.lb();
    h_flex()
        .gap(px(6.))
        .items_start()
        .child(ui::icon(Ico::TriangleAlert, px(13.), lb.attention_text))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(ty::SECONDARY)
                .text_color(lb.attention_text)
                .child(crate::ui::text::paragraph(text)),
        )
}

/// OpenRouter's provider data policy, shown with an OpenRouter server URL.
pub(super) fn openrouter_policy(data: Entity<AppData>, cx: &App) -> Div {
    let policy = data.read(cx).settings.open_router_data_policy;
    let detail = match policy {
        OpenRouterDataPolicy::PrivateOnly => getnotic_i18n::tr(
            "Every request is restricted to providers that do not collect inference data.",
        ),
        OpenRouterDataPolicy::AccountPolicy => getnotic_i18n::tr(
            "Provider eligibility follows your OpenRouter account, API-key, workspace, and guardrail settings.",
        ),
    };
    v_flex()
        .gap(px(6.))
        .child(
            h_flex()
                .gap(px(10.))
                .items_center()
                .child(
                    div()
                        .text_size(ty::BODY)
                        .text_color(cx.lb().text)
                        .child(getnotic_i18n::tr("Provider data use")),
                )
                .child(settings_row::picker(
                    "settings-openrouter-policy",
                    getnotic_i18n::tr(policy.label()),
                    OpenRouterDataPolicy::ALL
                        .iter()
                        .map(|p| {
                            (
                                SharedString::from(getnotic_i18n::tr(p.label())),
                                *p == policy,
                            )
                        })
                        .collect(),
                    move |index, window, cx| {
                        let chosen = OpenRouterDataPolicy::ALL[index];
                        let current = data.read(cx).settings.open_router_data_policy;
                        if chosen == OpenRouterDataPolicy::AccountPolicy && current != chosen {
                            confirm_account_policy(data.clone(), window, cx);
                        } else {
                            data.update(cx, |data, cx| {
                                data.update_settings(|s| s.open_router_data_policy = chosen, cx)
                            });
                        }
                    },
                )),
        )
        .child(settings_row::help(detail, cx))
}

fn confirm_account_policy(data: Entity<AppData>, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        let data = data.clone();
        alert
            .title(getnotic_i18n::tr("Follow your OpenRouter privacy policy?"))
            .description(getnotic_i18n::tr("Approved meeting transcripts, screen text, and Agent context may be sent to providers that retain requests or use them for training. GetNotic cannot verify the OpenRouter policy attached to this account, API key, workspace, or guardrail."))
            .confirm()
            .ok_text(getnotic_i18n::tr("Follow OpenRouter Policy"))
            .cancel_text(getnotic_i18n::tr("Cancel"))
            .on_ok(move |_, _, cx| {
                data.update(cx, |data, cx| {
                    data.update_settings(
                        |s| s.open_router_data_policy = OpenRouterDataPolicy::AccountPolicy,
                        cx,
                    )
                });
                true
            })
    });
}

/// What Think does with an Anthropic API URL.
pub(super) fn anthropic_note(cx: &App) -> Div {
    v_flex()
        .gap(px(4.))
        .child(
            div()
                .text_size(ty::BODY)
                .text_color(cx.lb().text)
                .child(getnotic_i18n::tr("Anthropic API")),
        )
        .child(settings_row::help(
            getnotic_i18n::tr("Think uses Anthropic's Messages API with prompt caching: Anthropic keeps the system prompt and shared context for about five minutes so repeated requests cost less. Agent Mode uses Anthropic's OpenAI-compatible endpoint."),
            cx,
        ))
}
