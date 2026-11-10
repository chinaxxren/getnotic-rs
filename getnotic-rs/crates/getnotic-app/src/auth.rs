use crate::state::AppData;
use crate::theme::{LbThemeExt as _, ty};
use base64::Engine as _;
use gpui_kit::component::{button::Button, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Context, IntoElement, ParentElement, Render, RenderImage, Styled, Window, div, img, px,
};
use std::sync::Arc;
use std::time::Duration;

pub struct LoginPage {
    qr_image: Option<Arc<RenderImage>>,
    error: Option<String>,
    requested: bool,
    session_id: Option<String>,
    /// `AppData::login_generation` this page was last shown for; a logout
    /// bumps it, which clears the QR code from the previous sign-in.
    generation: u64,
}

impl LoginPage {
    pub fn new() -> Self {
        Self {
            qr_image: None,
            error: None,
            requested: false,
            session_id: None,
            generation: 0,
        }
    }

    pub fn request_qr(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.requested = true;
        let device_info = format!(
            "GetNotic/{} ({}; {})",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        match getnotic_ai::getnotic_auth::create_qr(
            &getnotic_core::config::Config::global().base_url(),
            &device_info,
        ) {
            Ok(qr) => match decode_qr(&qr.qr_code) {
                Ok(image) => {
                    self.session_id = Some(qr.session_id.clone());
                    self.qr_image = Some(Arc::new(image));
                    self.error = None;
                    let session_id = qr.session_id;
                    let data = AppData::global(cx);
                    let page = cx.entity().clone();
                    cx.spawn(async move |_this, cx| {
                        let result = smol::unblock(move || {
                            getnotic_ai::getnotic_auth::wait_for_token(
                                &getnotic_core::config::Config::global().base_url(),
                                &getnotic_ai::getnotic_auth::QrSession {
                                    session_id,
                                    qr_code: String::new(),
                                    expires_at: 0,
                                },
                                Duration::from_secs(300),
                                |_| {},
                            )
                        })
                        .await;
                        match result {
                            Ok(login) => {
                                let _ = crate::bridge::complete_getnotic_login(
                                    &login.token,
                                    &login.user_id,
                                );
                                cx.update(|cx| {
                                    data.update(cx, |data, cx| data.mark_logged_in(cx));
                                    let _ = crate::bridge::start(&data, cx);
                                });
                            }
                            Err(error) => {
                                let message = getnotic_ai::getnotic_auth::qr_status_message(&error);
                                let _ = page.update(cx, |page, cx| {
                                    page.requested = false;
                                    page.qr_image = None;
                                    page.error = Some(message);
                                    cx.notify();
                                });
                            }
                        }
                    })
                    .detach();
                }
                Err(err) => self.error = Some(err),
            },
            Err(err) => self.error = Some(err.to_string()),
        }
        cx.notify();
    }
}

fn decode_qr(value: &str) -> Result<RenderImage, String> {
    let encoded = value
        .strip_prefix("data:image/png;base64,")
        .unwrap_or(value);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|err| format!("invalid QR image: {err}"))?;
    let image = image::load_from_memory(&bytes)
        .map_err(|err| format!("invalid QR image: {err}"))?
        .to_rgba8();
    Ok(RenderImage::new(vec![image::Frame::new(image)]))
}

impl Render for LoginPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lb = cx.lb().clone();
        let generation = AppData::global(cx).read(cx).login_generation;
        if generation != self.generation {
            self.generation = generation;
            self.qr_image = None;
            self.error = None;
            self.requested = false;
            self.session_id = None;
        }
        let logged_in = matches!(
            AppData::global(cx).read(cx).auth_state,
            crate::state::AuthState::LoggedIn
        );
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .bg(lb.window)
            .child(
                div()
                    .text_size(px(22.))
                    .text_color(lb.text)
                    .child(getnotic_i18n::tr("Sign in to GetNotic")),
            )
            .child(
                div()
                    .text_size(ty::BODY)
                    .text_color(lb.text_secondary)
                    .child(if logged_in {
                        getnotic_i18n::tr("Local service connected")
                    } else {
                        getnotic_i18n::tr("Sign in to show the QR code")
                    }),
            )
            .when_some(self.qr_image.as_ref(), |this, image| {
                this.child(img(image.clone()).size(px(240.)))
            })
            .when_some(self.error.as_ref(), |this, error| {
                this.child(div().text_color(lb.attention_text).child(error.clone()))
            })
            .when(self.qr_image.is_none() && !logged_in, |this| {
                this.child(
                    Button::new("getnotic-login")
                        .label(if self.requested {
                            getnotic_i18n::tr("Retry")
                        } else {
                            getnotic_i18n::tr("Log in")
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.request_qr(cx))),
                )
            })
    }
}
