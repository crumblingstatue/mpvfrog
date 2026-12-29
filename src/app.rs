//! Application state management

mod core;
mod playlist;
mod playlist_behavior;
pub mod tray;
pub mod ui;

use crate::playlist::PlaylistDecl;
pub use playlist_behavior::PlaylistBehavior;

use {
    self::{
        core::Core,
        tray::{AppToTrayMsg, AppTray},
    },
    crate::{
        config::Config,
        mpv_handler::{ActivePtyInput, MpvHandler},
    },
    egui_sf2g::egui::{self, Context, Event, Key},
    playlist::Playlist,
    std::{fmt::Display, path::PathBuf, sync::Mutex, time::Instant},
    zbus::names::BusName,
};

pub static LOG: Mutex<String> = Mutex::new(String::new());

/// Log a line to the application logger. Uses [`std::fmt`] syntax.
#[macro_export]
macro_rules! logln {
    ($($arg:tt)*) => {{
        use std::fmt::Write;
        let mut log = $crate::app::LOG.lock().unwrap();
        writeln!(log, $($arg)*).unwrap();
    }}
}

pub struct App {
    pub core: Core,
    pub ui: ui::Ui,
    pub tray_handle: Option<AppTray>,
    last_tooltip_update: Instant,
    pub modal: ModalPopup,
    // On every update, try to find and play this song
    try_to_play: Option<PathBuf>,
}

#[derive(Default)]
pub struct ModalPopup {
    payload: Option<ModalPayload>,
}

struct ModalPayload {
    title: String,
    msg: String,
    kind: ModalPayloadKind,
}

enum ModalPayloadKind {
    Warning,
    Error,
}

impl ModalPopup {
    pub fn warn(&mut self, title: &str, msg: impl Display) {
        self.payload = Some(ModalPayload {
            title: title.into(),
            msg: msg.to_string(),
            kind: ModalPayloadKind::Warning,
        });
    }
    pub fn error(&mut self, title: &str, msg: impl Display) {
        self.payload = Some(ModalPayload {
            title: title.into(),
            msg: msg.to_string(),
            kind: ModalPayloadKind::Error,
        });
    }
}

impl App {
    pub fn new(ctx: &Context, args: &crate::Args, cfg: Config) -> anyhow::Result<Self> {
        ctx.set_visuals(egui::Visuals::dark());
        ctx.set_zoom_factor(cfg.egui_zoom_factor);
        let mut core = Core {
            cfg,
            playlist: Playlist::default(),
            selected_song: 0,
            mpv_handler: MpvHandler::default(),
            playlist_behavior: PlaylistBehavior::Continue,
            user_stopped: true,
            song_change: false,
            played_path: None,
        };
        // Handle path argument for opening a folder (and optionally play a file)
        let mut play_this = None;
        if let Some(path) = &args.path {
            if path.is_dir() {
                core.cfg.music_folder = Some(path.clone());
            } else if path.is_file()
                && let Some(parent) = path.parent()
            {
                core.cfg.music_folder = Some(parent.to_owned());
                play_this = Some(path.strip_prefix(parent).unwrap());
            }
        }
        core.start_scan();
        let mut ui: ui::Ui = ui::Ui::new(&core.cfg);
        ui.recalc_filt_entries(&core);
        ui.apply_colorix_theme(core.cfg.theme.as_ref(), ctx);
        let tray_handle = match zbus::block_on(AppTray::establish()) {
            Ok(handle) => Some(handle),
            Err(e) => {
                eprintln!("Failed to establish tray connection: {e}");
                None
            }
        };
        let mut app = Self {
            ui,
            core,
            tray_handle,
            last_tooltip_update: Instant::now(),
            modal: ModalPopup::default(),
            try_to_play: None,
        };
        if let Some(this) = play_this {
            app.queue_to_play(this.to_path_buf());
        }
        Ok(app)
    }
    // Update common to bg and fg
    pub fn common_update(&mut self) {
        self.handle_mpv_events();
        if self.core.mpv_handler.update(&mut self.modal).is_break() {
            self.core.playlist_behavior = PlaylistBehavior::Stop;
        }
        self.core.handle_mpv_not_active(&mut self.modal);
        if self.core.playlist.update() {
            self.ui.recalc_filt_entries(&self.core);
            self.refocus();
        }
        if let Some(path) = &self.try_to_play {
            if let Some(pos) = self
                .core
                .playlist
                .iter()
                .position(|item| item.path == *path)
            {
                self.focus_and_play(pos);
                // Make sure to consume to not keep playing the same thing over and over again
                self.try_to_play = None;
            }
        }
    }

    pub fn fg_update(&mut self, ui: &mut egui::Ui) {
        self.common_update();
        if !ui.egui_wants_keyboard_input() {
            self.handle_egui_input(ui);
        }
        // Do the ui
        self.ui.update(&mut self.core, ui, &mut self.modal);
    }

    fn handle_mpv_events(&mut self) {
        while let Some(event) = self.core.mpv_handler.poll_event() {
            self.core.handle_event(event);
        }
    }

    /// Update when in the background (window not open)
    pub fn bg_update(&mut self) {
        self.common_update();
    }

    /// Update when tray popup is open
    pub fn tray_popup_update(&mut self, ctx: &Context) {
        if !ctx.egui_wants_keyboard_input() {
            self.handle_egui_input(ctx);
        }
        self.bg_update();
    }

    pub fn save(&mut self, egui_ctx: &Context) {
        self.core.save_mpv_values_to_cfg();
        self.core.cfg.egui_zoom_factor = egui_ctx.zoom_factor();
        self.core.cfg.pinned_folders = self.ui.file_dialog.storage_mut().pinned_folders.clone();
        let vec = serde_json::to_vec_pretty(&self.core.cfg).unwrap();
        std::fs::write(Config::path(), vec).unwrap();
    }

    fn handle_egui_input(&mut self, ctx: &Context) {
        ctx.input(|input| {
            if input.key_pressed(Key::Space) && !self.core.mpv_handler.active() {
                self.core.play_selected_song(&mut self.modal);
                return;
            }
            for ev in &input.raw.events {
                let mpv_active =
                    matches!(self.core.mpv_handler.active_pty_input, ActivePtyInput::Mpv);
                match ev {
                    Event::Text(s) => match s.as_str() {
                        " " if mpv_active => self.core.play_or_toggle_pause(&mut self.modal),
                        "<" if mpv_active => self.core.play_prev(&mut self.modal),
                        ">" if mpv_active => self.core.play_next(&mut self.modal),
                        s => {
                            self.core.mpv_handler.send_input(s);
                        }
                    },
                    Event::Key {
                        key,
                        pressed: true,
                        modifiers: _,
                        repeat: _,
                        physical_key: _,
                    } => match key {
                        Key::ArrowUp => self.core.mpv_handler.send_input("\x1b[A"),
                        Key::ArrowDown => self.core.mpv_handler.send_input("\x1b[B"),
                        Key::ArrowRight => self.core.mpv_handler.send_input("\x1b[C"),
                        Key::ArrowLeft => self.core.mpv_handler.send_input("\x1b[D"),
                        Key::Backspace => {
                            self.core.cfg.speed = 1.0;
                            self.core.mpv_handler.send_input("\x08");
                        }
                        _ => (),
                    },
                    _ => (),
                }
            }
        });
    }

    pub(crate) fn paused_or_stopped(&self) -> bool {
        !self.core.mpv_handler.active() || self.core.mpv_handler.paused()
    }

    pub fn currently_playing_name(&self) -> Option<&str> {
        let item = self.core.playlist.get(self.core.selected_song)?;
        match &item.title {
            Some(title) => Some(title),
            None => item.path.file_name().and_then(|name| name.to_str()),
        }
    }

    pub(crate) fn update_tooltip(&mut self) {
        // Don't spam DBus with updates every frame
        if self.last_tooltip_update.elapsed().as_secs() >= 1 {
            self.last_tooltip_update = Instant::now();
        } else {
            return;
        }
        let mut buf = String::new();
        if let Some(currently_playing) = self.currently_playing_name() {
            buf.push_str(currently_playing);
            buf.push('\n');
        }
        if let Some(last) = self.core.mpv_handler.mpv_output().lines().last() {
            buf.push_str(last);
        }
        if let Some(trhandle) = &self.tray_handle {
            trhandle
                .sender
                .send(AppToTrayMsg::UpdateHoverText(buf))
                .unwrap();
            zbus::block_on(async {
                trhandle
                    .conn
                    .emit_signal(
                        None::<BusName>,
                        "/StatusNotifierItem",
                        "org.kde.StatusNotifierItem",
                        "NewToolTip",
                        &(),
                    )
                    .await
            })
            .unwrap();
        }
    }

    pub(crate) fn update_volume(&mut self) {
        if let Some(vol) = self.core.mpv_handler.ipc(|b| b.observed.volume) {
            self.core.cfg.volume = vol;
        }
    }
    pub(crate) fn focus(&mut self, idx: usize) {
        self.core.selected_song = idx;
        self.ui.focus_on = Some(idx);
    }
    pub(crate) fn focus_and_play(&mut self, idx: usize) {
        self.focus(idx);
        self.core.play_selected_song(&mut self.modal);
    }
    pub(crate) fn refocus(&mut self) {
        if let Some(path) = &self.core.played_path {
            if let Some(pos) = self.core.playlist.pos_of_path(path) {
                self.focus(pos);
            }
        }
    }
    pub(crate) fn queue_to_play(&mut self, path: PathBuf) {
        self.try_to_play = Some(path);
    }
}

pub(crate) fn open_folder(core: &mut Core, path: PathBuf) {
    core.cfg.music_folder = Some(path);
    core.start_scan();
}

pub(crate) fn load_playlist_file(core: &mut Core, path: PathBuf) -> anyhow::Result<()> {
    let src = std::fs::read_to_string(&path)?;
    let decl = PlaylistDecl::parse(&src)?;
    core.playlist
        .load_from_playlist_decl(&decl, path.parent().unwrap())?;
    Ok(())
}
