use gt_core::{AccentPreset, AppCommand, AuthStatus, ThemeMode};
use rust_glass::prelude::*;

use crate::GlassTubeApp;

/// Draws the centered Liquid-Glass Welcome & Google Sign-In screen when signed out.
pub fn show_onboarding(app: &mut GlassTubeApp, ctx: &mut Context) {
    let screen = ctx.screen;
    let top_y = app.title_bar_inset();
    let usable_h = (screen.height() - top_y).max(320.0);
    let card_w = (screen.width() - 48.0).clamp(320.0, 520.0);
    let card_h = if app.show_cookie_paste {
        (usable_h - 48.0).clamp(420.0, 620.0)
    } else {
        (usable_h - 48.0).clamp(340.0, 440.0)
    };
    let center = vec2(screen.center().x, top_y + usable_h * 0.5);
    let panel_rect = Rect::from_center_size(center, vec2(card_w, card_h));

    let is_signing_in = matches!(app.auth_status, AuthStatus::SigningIn { .. });

    Panel::new("onboarding_card", panel_rect)
        .padding(28.0)
        .show(ctx, |ui| {
            ScrollArea::new().id("onboarding_scroll").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("GlassTube");
                    ui.spacer();
                    let theme_icon = match app.config.theme_mode {
                        ThemeMode::Dark => Icon::Sun,
                        ThemeMode::Light => Icon::Moon,
                    };
                    if ui.add(Button::icon_only(theme_icon)).clicked() {
                        app.toggle_theme();
                    }
                });

                ui.secondary("YouTube Music, reimagined in pure Rust & optical Liquid Glass.");
                ui.space(12.0);
                ui.separator();
                ui.space(12.0);

                match &app.auth_status {
                    AuthStatus::SigningIn { message } => {
                        ui.card(|ui| {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.space(8.0);
                                ui.label(message);
                            });
                            ui.space(6.0);
                            ui.caption(
                                "Complete sign-in in the Google window. Passkeys, 2FA, and Brand Accounts are supported.",
                            );
                        });
                        ui.space(12.0);
                    }
                    _ => {
                        ui.strong("Sign in with your Google Account");
                        ui.caption(
                            "Opens a temporary native sign-in window that closes immediately after capturing your session and stores credentials encrypted in your OS keyring.",
                        );
                        ui.space(12.0);
                    }
                }

                ui.add_enabled(!is_signing_in, |ui| {
                    if ui
                        .prominent_button("Sign in with Google")
                        .clicked()
                    {
                        app.send_command(AppCommand::StartWebViewSignIn);
                    }
                });

                ui.space(8.0);
                ui.horizontal(|ui| {
                    let toggle_label = if app.show_cookie_paste {
                        "Hide Cookie Paste"
                    } else {
                        "Paste Browser Cookies"
                    };
                    if ui.button(toggle_label).clicked() {
                        app.show_cookie_paste = !app.show_cookie_paste;
                    }
                    ui.spacer();
                    if ui.button("Continue as Guest").clicked() {
                        app.send_command(AppCommand::EnterGuestPreview);
                    }
                });

                if app.show_cookie_paste {
                    ui.space(12.0);
                    ui.card(|ui| {
                        ui.strong("Import from Browser DevTools or Cookie Export");
                        ui.caption(
                            "Paste a Cookie header, DevTools request headers from music.youtube.com, or a JSON cookie array.",
                        );
                        ui.space(6.0);
                        ui.add(
                            TextEdit::new(&mut app.cookie_paste_buf)
                                .hint("Cookie: SAPISID=...; SID=...; __Secure-3PAPISID=...")
                                .rows(4),
                        );
                        ui.space(8.0);
                        ui.add_enabled(
                            !is_signing_in && !app.cookie_paste_buf.trim().is_empty(),
                            |ui| {
                                if ui.prominent_button("Verify & Sign In").clicked() {
                                    let raw = app.cookie_paste_buf.clone();
                                    app.send_command(AppCommand::SignInWithCookieInput(raw));
                                }
                            },
                        );
                    });
                }

                ui.space(14.0);
                ui.separator();
                ui.space(10.0);

                ui.caption("Accent Glow");
                ui.space(4.0);
                ui.horizontal(|ui| {
                    for preset in AccentPreset::ALL {
                        let selected = app.config.accent == preset;
                        let clicked = if selected {
                            ui.prominent_button(preset.label()).clicked()
                        } else {
                            ui.button(preset.label()).clicked()
                        };
                        if clicked {
                            app.set_accent(preset);
                        }
                    }
                });
            });
        });
}
