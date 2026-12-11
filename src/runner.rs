//! Launch and main loop of the application

use {
    crate::{
        app::{self, App, tray::EventFlags},
        config::Config,
        rect_math::{Rect, Vec2, rect_ensure_within},
        util::result_ext::ResultModalExt as _,
    },
    egui_sf2g::{
        SfEgui, egui,
        sf2g::{
            cpp::FBox,
            graphics::{Color, FloatRect, RenderTarget, RenderWindow, View},
            system::{Vector2, Vector2i},
            window::{Event, Key, Scancode, Style, VideoMode},
        },
    },
    std::{path::PathBuf, time::Duration},
    x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode},
};

struct CtxMenuWin {
    rw: FBox<RenderWindow>,
    sf_egui: SfEgui,
}

// Make sure the right system fonts are selected
fn ensure_fonts_resolved(ctx: &egui::Context) {
    ctx.fonts_mut(|f| {
        f.layout_no_wrap(
            // Make sure both color emoji and regular numeric glyphs are selected first
            "1❤️".into(),
            egui::FontId::proportional(1.0),
            egui::Color32::WHITE,
        )
    });
}

pub fn run(
    title: &str,
    mut instance_listener: Option<existing_instance::Listener>,
    args: crate::Args,
) {
    let cfg = match Config::load_if_exists() {
        Some(result) => match result {
            Ok(cfg) => cfg,
            Err(e) => {
                eprintln!("Fatal: Failed to load config: {e}");
                return;
            }
        },
        None => Config::default(),
    };
    let mut rw = RenderWindow::new(
        (cfg.window_size[0], cfg.window_size[1]),
        title,
        Style::RESIZE,
        &Default::default(),
    )
    .unwrap();
    let mut tray_popup_win = None;
    rw.set_framerate_limit(60);
    let mut sf_egui = SfEgui::default();
    let sys_font_provider = std::sync::Arc::new(egui_system_font_frog::SystemFontProvider::new());
    sf_egui
        .context()
        .add_font_provider(sys_font_provider.clone());
    ensure_fonts_resolved(sf_egui.context());
    let mut app = match App::new(sf_egui.context(), &args, cfg) {
        Ok(app) => app,
        Err(e) => {
            eprintln!("Failed to start mpvfrog: {e:?}");
            return;
        }
    };
    // HAX: Run a single pass to update egui zoom factor before first resize event.
    // This is required to calculate initial screen rect properly.
    let _ = sf_egui.run(&mut rw, |_rw, _ui| {});
    let mut win_vis_state = WindowVisState::Visible;
    'mainloop: loop {
        let mut event_flags;
        if let Some(trhandle) = &mut app.tray_handle {
            trhandle.update();
            event_flags = trhandle.event_flags.take();
        } else {
            event_flags = EventFlags::default();
        }
        if let Some(listener) = &mut instance_listener
            && let Some(mut stream) = listener.accept()
            && let Some(msg) = stream.recv()
        {
            match msg {
                existing_instance::Msg::String(path) => {
                    let path: PathBuf = path.into();
                    if path.is_dir() {
                        app::open_folder(&mut app.core, path);
                    } else if path.is_file()
                        && let Some(parent) = path.parent()
                    {
                        app::open_folder(&mut app.core, parent.to_owned());
                        let stripped = path.strip_prefix(parent).unwrap();
                        app.queue_to_play(stripped.to_path_buf());
                    }
                }
                existing_instance::Msg::Nudge => {
                    event_flags.activated = true;
                }
                _ => {}
            }
        }
        if event_flags.quit_clicked {
            break;
        }
        if event_flags.activated {
            // First, close the tray popup if it's open
            if tray_popup_win.is_some() {
                tray_popup_win = None;
            } else {
                // Try to focus unfocused window first, only hide if already focused
                if matches!(win_vis_state, WindowVisState::Visible) && !rw.has_focus() {
                    rw.set_visible(false);
                    rw.set_visible(true);
                } else {
                    toggle_win_visible(&mut tray_popup_win, &mut win_vis_state, &mut rw);
                }
            }
        }
        if let Some((x, y)) = event_flags.ctx_menu.take() {
            if tray_popup_win.is_some() {
                tray_popup_win = None;
            } else {
                let desired = Rect {
                    pos: Vec2 { x, y },
                    size: Vec2 { x: 200, y: 116 },
                };
                let desk_size = VideoMode::desktop_mode();
                let desk_rect = Rect {
                    pos: Vec2 { x: 0, y: 0 },
                    size: Vec2 {
                        x: desk_size.width as i32,
                        y: desk_size.height as i32,
                    },
                };
                let put_rect = rect_ensure_within(desired, desk_rect, Vec2 { x: 12, y: 36 });
                let mut rw = RenderWindow::new(
                    (put_rect.size.x as u32, put_rect.size.y as u32),
                    "",
                    Style::NONE,
                    &Default::default(),
                )
                .unwrap();
                // Skip taskbar for context popup window
                if let Err(e) = skip_taskbar_for_window_x11(&rw) {
                    eprintln!("Failed to skip taskbar for ctx popup: {e}");
                }
                rw.set_position((put_rect.pos.x, put_rect.pos.y).into());
                rw.set_vertical_sync_enabled(true);
                let sf_egui = SfEgui::default();
                sf_egui
                    .context()
                    .add_font_provider(sys_font_provider.clone());
                ensure_fonts_resolved(sf_egui.context());
                app.ui
                    .apply_colorix_theme(app.core.cfg.theme.as_ref(), sf_egui.context());
                tray_popup_win = Some(CtxMenuWin { rw, sf_egui });
            }
        }
        app.update_tooltip();
        if matches!(win_vis_state, WindowVisState::Visible) {
            while let Some(event) = rw.poll_event() {
                sf_egui.add_event(&event);
                match event {
                    Event::Closed => {
                        if app.tray_handle.is_none() {
                            eprintln!("No tray handle, quitting.");
                            break 'mainloop;
                        }
                        toggle_win_visible(&mut tray_popup_win, &mut win_vis_state, &mut rw);
                    }
                    Event::Resized { width, height } => {
                        rw.set_view(
                            &View::from_rect(FloatRect::new(0., 0., width as f32, height as f32))
                                .unwrap(),
                        );
                    }
                    Event::KeyPressed {
                        code, ctrl, scan, ..
                    } => {
                        // Shortcut keys
                        if code == Key::Escape && !sf_egui.context().egui_wants_keyboard_input() {
                            toggle_win_visible(&mut tray_popup_win, &mut win_vis_state, &mut rw);
                        }
                        if code == Key::Q && ctrl {
                            break 'mainloop;
                        }
                        if code == Key::O && ctrl {
                            app.ui.file_dialog.pick_directory();
                        }
                        if scan == Scancode::VolumeDown {
                            app.core.mpv_handler.send_input("9");
                        }
                        if scan == Scancode::VolumeUp {
                            app.core.mpv_handler.send_input("0");
                        }
                    }
                    _ => {}
                }
            }
            let di = sf_egui
                .run(&mut rw, |_rw, ui| {
                    app.fg_update(ui);
                })
                .unwrap();
            sf_egui.draw(di, &mut rw, None);
            rw.display();
            // Update tray window if visible
            if let Some(win) = &mut tray_popup_win {
                app.tray_popup_update(win.sf_egui.context());
                let msg = update_tray_window(win, &mut app);
                if let Some(msg) = msg {
                    match msg {
                        TrayUpdateMsg::QuitApp => break 'mainloop,
                        TrayUpdateMsg::CloseTray => tray_popup_win = None,
                        TrayUpdateMsg::FocusApp => {
                            toggle_win_visible(&mut tray_popup_win, &mut win_vis_state, &mut rw)
                        }
                    }
                }
            }
        } else {
            // Update tray window if visible
            if let Some(win) = &mut tray_popup_win {
                app.tray_popup_update(win.sf_egui.context());
                let msg = update_tray_window(win, &mut app);
                if let Some(msg) = msg {
                    match msg {
                        TrayUpdateMsg::QuitApp => break 'mainloop,
                        TrayUpdateMsg::CloseTray => tray_popup_win = None,
                        TrayUpdateMsg::FocusApp => {
                            toggle_win_visible(&mut tray_popup_win, &mut win_vis_state, &mut rw)
                        }
                    }
                }
            } else {
                app.bg_update();
                std::thread::sleep(Duration::from_millis(250));
            }
        }
        if app.ui.quit_requested {
            break;
        }
    }
    let Vector2 { x, y } = rw.size();
    app.core.cfg.window_size = [x, y];
    app.save(sf_egui.context());
}

fn skip_taskbar_for_window_x11(rw: &RenderWindow) -> anyhow::Result<()> {
    let native = rw.system_handle();
    let (conn, _) = x11rb::connect(None)?;
    let utility = conn
        .intern_atom(false, b"_NET_WM_STATE_SKIP_TASKBAR")?
        .reply()?
        .atom;
    let property = conn.intern_atom(false, b"_NET_WM_STATE")?.reply()?.atom;
    x11rb::protocol::xproto::change_property(
        &conn,
        PropMode::REPLACE,
        native as u32,
        property,
        AtomEnum::ATOM,
        32,
        1,
        &utility.to_le_bytes(),
    )?
    .check()?;
    Ok(())
}

enum WindowVisState {
    Visible,
    Hidden { prev_pos: Vector2i },
}

fn toggle_win_visible(
    tray_popup_win: &mut Option<CtxMenuWin>,
    state: &mut WindowVisState,
    rw: &mut RenderWindow,
) {
    if tray_popup_win.is_some() {
        *tray_popup_win = None;
    }
    match *state {
        WindowVisState::Visible => {
            *state = WindowVisState::Hidden {
                prev_pos: rw.position(),
            };
            rw.set_visible(false);
        }
        WindowVisState::Hidden { prev_pos } => {
            rw.set_visible(true);
            rw.set_position(prev_pos);
            *state = WindowVisState::Visible;
        }
    }
}

enum TrayUpdateMsg {
    QuitApp,
    CloseTray,
    FocusApp,
}

fn update_tray_window(win: &mut CtxMenuWin, app: &mut App) -> Option<TrayUpdateMsg> {
    let mut msg = None;
    while let Some(event) = win.rw.poll_event() {
        win.sf_egui.add_event(&event);
        match event {
            Event::KeyPressed { scan, .. } => {
                if scan == Scancode::VolumeDown {
                    app.core.mpv_handler.send_input("9");
                }
                if scan == Scancode::VolumeUp {
                    app.core.mpv_handler.send_input("0");
                }
            }
            Event::LostFocus => {
                return Some(TrayUpdateMsg::CloseTray);
            }
            _ => {}
        }
    }
    win.rw.clear(Color::MAGENTA);
    let di = win
        .sf_egui
        .run(&mut win.rw, |_rw, ui| {
            let mut quit = false;
            egui::CentralPanel::default().show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::Label::new(crate::APP_LABEL).sense(egui::Sense::click()))
                        .clicked()
                    {
                        msg = Some(TrayUpdateMsg::FocusApp);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Quit").clicked() {
                            quit = true;
                        }
                        if ui
                            .selectable_label(app.core.cfg.video, "📽️")
                            .on_hover_text("video")
                            .clicked()
                        {
                            app.core.cfg.video ^= true;
                            app.core
                                .mpv_handler
                                .ipc(|b| b.set_video(app.core.cfg.video))
                                .err_popup("Video set error", &mut app.modal);
                        }
                    })
                });
                ui.horizontal(|ui| {
                    ui.label("🔈");
                    app.update_volume();
                    let re = ui.add(egui::Slider::new(&mut app.core.cfg.volume, 0..=150));
                    if re.changed() {
                        app.core
                            .mpv_handler
                            .ipc(|b| b.set_volume(app.core.cfg.volume))
                            .err_popup("Volume set error", &mut app.modal);
                    }
                });

                if let Some(name) = app.currently_playing_name() {
                    ui.add(egui::Label::new(name).wrap_mode(egui::TextWrapMode::Truncate));
                }
                ui.add_space(4.0);
                egui::Aligned::new(egui::Align2::CENTER_TOP).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button(app::ui::ICO_PREV).clicked() {
                            app.core.play_prev(&mut app.modal);
                        }
                        let play_pause_label = if app.paused_or_stopped() {
                            "▶"
                        } else {
                            "⏸"
                        };
                        if ui.button(play_pause_label).clicked() {
                            app.core.play_or_toggle_pause(&mut app.modal);
                        }
                        if ui.button("⏹").clicked() {
                            app.core.stop_music();
                        }
                        if ui.button(app::ui::ICO_NEXT).clicked() {
                            app.core.play_next(&mut app.modal);
                        }
                    });
                });
            });
            if quit {
                msg = Some(TrayUpdateMsg::QuitApp);
            }
        })
        .unwrap();

    win.sf_egui.draw(di, &mut win.rw, None);
    win.rw.display();
    msg
}
