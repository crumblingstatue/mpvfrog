mod color_theme_window;
mod custom_demuxers_window;
mod mpv_console_window;

use {
    self::custom_demuxers_window::CustomDemuxersWindow,
    super::{Core, LOG, ModalPopup, PlaylistBehavior},
    crate::{
        app::core::PlayArgs,
        config::{Config, CustomDemuxerEntry},
        ipc::Bridge,
        mpv_handler::ActivePtyInput,
        time_fmt::FfmpegTimeFmt,
        util::{
            egui_ext::EguiResponseExt as _,
            result_ext::ResultModalExt as _,
            str_ext::{StrExt as _, trim_lines},
        },
    },
    color_theme_window::ColorThemeWindow,
    egui_colors::{Colorix, tokens::ThemeColor},
    egui_sf2g::egui::{
        self, Align, Button, CentralPanel, ComboBox, Context, ScrollArea, TextEdit,
        scroll_area::ScrollSource, text::CharIndex,
    },
    fuzzy_matcher::{FuzzyMatcher as _, skim::SkimMatcherV2},
    mpv_console_window::MpvConsoleWindow,
    std::{path::Path, process::Command},
};

#[derive(Default)]
struct Windows {
    custom_demuxers: CustomDemuxersWindow,
    color_theme: ColorThemeWindow,
    mpv_console: MpvConsoleWindow,
}

impl Windows {
    fn update(&mut self, core: &mut Core, ctx: &Context, colorix: &mut Option<Colorix>) {
        self.custom_demuxers.update(core, ctx);
        self.color_theme.update(core, ctx, colorix);
        self.mpv_console.update(core, ctx);
    }
}

#[derive(Default)]
pub struct Ui {
    windows: Windows,
    filter_string: String,
    /// This is set to true when filter string has been changed.
    ///
    /// When this happens, we'll try to scroll to the selected song if we can
    filter_changed: bool,
    output_source: OutputSource,
    pub file_dialog: egui_file_dialog::FileDialog,
    colorix: Option<Colorix>,
    filtered_entries: Vec<usize>,
    ab_loop_a: f64,
    ab_loop_b: f64,
    /// If `Some`, focus on the playlist item with that index
    pub focus_on: Option<usize>,
    /// Which filtered entry is selected (up and down keys while filter box is focused)
    selected_filtered_entry: Option<usize>,
    pub quit_requested: bool,
    playlist_scroll_to_y: Option<f32>,
}

impl Ui {
    pub fn new(cfg: &Config) -> Self {
        let mut this = Self::default();
        this.configure(cfg);
        this
    }
}

#[derive(Default, PartialEq, Eq)]
enum OutputSource {
    #[default]
    Mpv,
    Demuxer,
    Log,
}

pub const ICO_PREV: &str = "⏮";
pub const ICO_NEXT: &str = "⏭";

enum FileDialogOp {
    LoadMusicFolder,
    LoadPlaylistFile,
}

impl Ui {
    pub(super) fn update(&mut self, core: &mut Core, ui: &mut egui::Ui, modal: &mut ModalPopup) {
        if let Some(payload) = &mut modal.payload {
            let mut close = false;
            egui::Modal::new(egui::Id::unique("modal_popup")).show(ui, |ui| {
                let (icon, color) = match payload.kind {
                    super::ModalPayloadKind::Warning => ("⚠️", egui::Color32::YELLOW),
                    super::ModalPayloadKind::Error => ("❗", egui::Color32::RED),
                };
                ui.horizontal_centered(|ui| {
                    ui.label(egui::RichText::new(icon).color(color).size(30.0));
                    ui.vertical_centered(|ui| {
                        ui.heading(&payload.title);
                        ui.separator();
                        ui.label(&payload.msg);
                        ui.separator();
                        if ui.button("Ok").clicked() {
                            close = true;
                        }
                    });
                });
            });
            if close {
                modal.payload = None;
            }
        }
        self.file_dialog.update(ui);
        if let Some(path) = self.file_dialog.take_picked() {
            match self.file_dialog.user_data::<FileDialogOp>() {
                Some(FileDialogOp::LoadMusicFolder) => crate::app::open_folder(core, path),
                Some(FileDialogOp::LoadPlaylistFile) => {
                    match crate::app::load_playlist_file(core, path) {
                        Ok(()) => {}
                        Err(e) => {
                            modal.error("Error loading playlist", e);
                        }
                    }
                }
                None => eprintln!("BUG: No operation!"),
            }
        }
        // Update windows first, because central panel can steal input (for hacky reasons)
        self.windows.update(core, ui, &mut self.colorix);
        egui::Panel::top("top_panel").show(ui, |ui| self.top_panel_ui(core, ui, modal));
        CentralPanel::default().show(ui, |ui| self.central_panel_ui(core, ui, modal));
    }
    fn top_panel_ui(&mut self, core: &mut Core, ui: &mut egui::Ui, modal: &mut ModalPopup) {
        ui.horizontal_centered(|ui| {
            ui.menu_button(crate::APP_LABEL, |ui| {
                if ui
                    .add(Button::new("📂 Open music folder...").shortcut_text("Ctrl+O"))
                    .clicked()
                {
                    self.file_dialog.pick_directory();
                    self.file_dialog
                        .set_user_data(FileDialogOp::LoadMusicFolder);
                }
                if ui.add(Button::new("Load playlist file...")).clicked() {
                    self.file_dialog.pick_file();
                    self.file_dialog
                        .set_user_data(FileDialogOp::LoadPlaylistFile);
                }
                if ui
                    .button("🔍 Focus song")
                    .on_hover_text("Focus currently playing song in playlist")
                    .clicked()
                {
                    if let Some(idx) = self.index_of_selected_song_in_filtered(core) {
                        self.playlist_scroll_to_y =
                            Some(playlist_row_y_pos(idx, playlist_row_h(ui)));
                    }
                    self.focus_on = Some(core.selected_song);
                }
                if ui.button("🖥️ Mpv console").clicked() {
                    self.windows.mpv_console.open ^= true;
                }
                egui::menu::SubMenuButton::new("⚙️ Preferences...")
                    .config(
                        egui::menu::MenuConfig::default()
                            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
                    )
                    .ui(ui, |ui| {
                        egui::gui_zoom::zoom_menu_buttons(ui);
                        ui.separator();
                        ui.checkbox(&mut core.cfg.follow_symlinks, "Follow symlinks")
                            .on_hover_text("Follow symbolic links when reading a directory");
                        ui.checkbox(&mut core.cfg.skip_hidden, "Skip hidden entries")
                            .on_hover_text("Skip hidden files/directories");
                        ui.horizontal(|ui| {
                            ui.label("Scan max depth");
                            ui.add(
                                egui::DragValue::new(&mut core.cfg.scan_max_depth).range(1..=50),
                            );
                        });
                        ui.separator();
                        if ui.button("🎶 Custom demuxers...").clicked() {
                            self.windows.custom_demuxers.open ^= true;
                            ui.close();
                        }
                        if ui.button("💎 Color theme config").clicked() {
                            self.windows.color_theme.open ^= true;
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("📃 Open config file").clicked() {
                            xdg_open_path(&Config::path());
                        }
                    });
                ui.separator();
                ui.label(concat!("🐸 mpvfrog ", env!("CARGO_PKG_VERSION")));
                ui.separator();
                if ui
                    .add(Button::new("🚪 Quit").shortcut_text("Ctrl+Q"))
                    .clicked()
                {
                    self.quit_requested = true;
                }
            });
            ui.group(|ui| {
                ui.label(core.playlist.label());
                if ui.button("🔃").on_hover_text("Rescan (F5)").clicked()
                    || ui.input(|inp| inp.key_pressed(egui::Key::F5))
                {
                    core.start_scan();
                }
            });
            ui.label("🔎");
            let ctrl_f = ui.input(|inp| inp.key_pressed(egui::Key::F) && inp.modifiers.ctrl);
            let (key_up, key_down) = ui.input_mut(|inp| {
                (
                    inp.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                    inp.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                )
            });
            let re =
                ui.add(TextEdit::singleline(&mut self.filter_string).hint_text("Filter (ctrl+f)"));
            if re.changed() {
                self.filter_changed = true;
                self.recalc_filt_entries(core);
                self.selected_filtered_entry = None;
            }
            if key_up || key_down {
                if key_up {
                    if let Some(selected) = &mut self.selected_filtered_entry {
                        *selected = selected.saturating_sub(1);
                    }
                } else if key_down {
                    match &mut self.selected_filtered_entry {
                        Some(selected) => {
                            if *selected + 1 < self.filtered_entries.len() {
                                *selected += 1;
                            }
                        }
                        None => {
                            // Try to find currently playing song and set the selected filtered
                            // entry to that.
                            // If that fails, set it to 0.
                            let pos_of_cur_playing = self
                                .filtered_entries
                                .iter()
                                .position(|en| *en == core.selected_song);
                            self.selected_filtered_entry = Some(pos_of_cur_playing.unwrap_or(0));
                        }
                    }
                }
                if let Some(selected) = self.selected_filtered_entry {
                    core.selected_song = self.filtered_entries[selected];
                    self.focus_on = Some(self.filtered_entries[selected]);
                }
            }
            if self.selected_filtered_entry.is_some()
                && re.lost_focus()
                && ui.input(|inp| inp.key_pressed(egui::Key::Enter))
            {
                core.play_selected_song(modal);
            }
            if ctrl_f {
                re.request_focus();
            }
            ui.label("▶").on_hover_text("Playlist behavior");
            ComboBox::new("playlist_behavior_cb", "")
                .selected_text(core.playlist_behavior.label())
                .show_ui(ui, |ui| {
                    use self::PlaylistBehavior::*;
                    ui.selectable_value(&mut core.playlist_behavior, Stop, Stop.label());
                    ui.selectable_value(&mut core.playlist_behavior, Continue, Continue.label());
                    ui.selectable_value(&mut core.playlist_behavior, RepeatOne, RepeatOne.label());
                    ui.selectable_value(
                        &mut core.playlist_behavior,
                        RepeatPlaylist,
                        RepeatPlaylist.label(),
                    );
                });
            if core.playlist.is_scanning() {
                ui.spinner();
                if ui.button("X").clicked() {
                    core.playlist.cancel_scan();
                }
            }
        });
    }

    pub(crate) fn recalc_filt_entries(&mut self, core: &Core) {
        let matcher = SkimMatcherV2::default();
        let prepared_filter = self.filter_string.replace(char::is_whitespace, "");
        let mut scored_indices: Vec<(usize, i64)> = core
            .playlist
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                item.path.to_str().and_then(|path_str| {
                    matcher
                        .fuzzy_match(path_str, &prepared_filter)
                        .map(|score| (idx, score))
                })
            })
            .collect();
        scored_indices.sort_by(|(_, score1), (_, score2)| score1.cmp(score2).reverse());
        self.filtered_entries = scored_indices
            .into_iter()
            .map(|(idx, _score)| idx)
            .collect();
    }

    fn central_panel_ui(&mut self, core: &mut Core, ui: &mut egui::Ui, modal: &mut ModalPopup) {
        let row_h = playlist_row_h(ui);
        let mut scroll_area = ScrollArea::vertical()
            .max_height(200.0)
            .auto_shrink([false; 2])
            .id_salt("song_scroll")
            .scroll_source(ScrollSource::ALL);
        if let Some(mut y) = self.playlist_scroll_to_y {
            // Avoid scrolling negative ("glitches" scroll area for a frame)
            if y < 0. {
                y = 0.;
            }
            scroll_area = scroll_area.vertical_scroll_offset(y);
            self.playlist_scroll_to_y = None;
        }
        scroll_area.show_rows(ui, row_h, self.filtered_entries.len(), |ui, range| {
            if self.filtered_entries.is_empty() {
                let not_shown_count = core.playlist.len();
                ui.label(format!("<No results> ({not_shown_count} not shown)"));
            }
            for &i in &self.filtered_entries[range] {
                let Some(item) = &core.playlist.get(i) else {
                    // We assume it's OOB because playlist is too short for full range,
                    // so we break
                    break;
                };
                let path = &item.path;
                let re = ui.selectable_label(core.selected_song == i, item.label());
                let mut play_with: Option<CustomDemuxerEntry> = None;
                re.context_menu(|ui| {
                    ui.menu_button("Play as", |ui| {
                        for demux in &core.cfg.custom_demuxers {
                            if ui.button(&demux.name).clicked() {
                                play_with = Some(demux.clone());
                            }
                        }
                    });
                    if ui.button("Mix with current").clicked() {
                        let full_path = core.playlist.root_path.join(path);
                        core.mpv_handler
                            .ipc(|b| b.add_audio(full_path.as_os_str().to_str().unwrap()))
                            .err_popup("Failed to add track", modal);
                    }
                    if ui.button("Copy full path").clicked() {
                        let full_path = core.playlist.root_path.join(path);
                        ui.ctx().copy_text(full_path.to_string_lossy().into_owned());
                    }
                });
                if let Some(demux) = play_with
                    && let Some(path) = core.playlist.path_at_index(i)
                {
                    let second_path = core.playlist.second_path_at_index(i);
                    let args = PlayArgs {
                        path: &path,
                        second_path: second_path.as_deref(),
                        demuxer_en: Some(demux),
                    };
                    core.play_song_with_demuxer(args, modal);
                }
                if self.focus_on.is_some_and(|idx| idx == i) {
                    re.scroll_to_me(Some(Align::Center));
                    self.focus_on = None;
                }
                if re.clicked() {
                    core.selected_song = i;
                    core.play_selected_song(modal);
                    break;
                }
            }
        });

        // We are probably interested in the top of the list when filtering, since that's where the
        // top entries are
        if self.filter_changed {
            self.playlist_scroll_to_y = Some(0.0);
            // Except if the filter is empty, the user probably would like to see the
            // currently selected song, since they are not filtering anymore
            if self.filter_string.is_empty()
                && let Some(idx) = self.index_of_selected_song_in_filtered(core)
            {
                self.playlist_scroll_to_y = Some(playlist_row_y_pos(idx, row_h));
            }
        }
        // Scroll to the newly playing song when the song changed
        if core.song_change
            && let Some(idx) = self.index_of_selected_song_in_filtered(core)
        {
            self.playlist_scroll_to_y = Some(playlist_row_y_pos(idx, row_h));
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.group(|ui| {
                if ui.add(Button::new(ICO_PREV)).clicked() {
                    core.play_prev(modal);
                }
                let active = core.mpv_handler.active();
                let icon = if active && !core.mpv_handler.paused() {
                    "⏸"
                } else {
                    "▶"
                };
                if ui.add(Button::new(icon)).clicked() {
                    if active {
                        core.mpv_handler
                            .ipc(Bridge::toggle_pause)
                            .err_popup("Toggle pause error", modal);
                    } else {
                        core.play_selected_song(modal);
                    }
                }
                if ui.add_enabled(active, Button::new("⏹")).clicked() {
                    core.stop_music();
                }
                if ui.add(Button::new(ICO_NEXT)).clicked() {
                    core.play_next(modal);
                }
            });
            ui.group(|ui| {
                match core
                    .mpv_handler
                    .ipc(|b| (b.observed.volume, b.observed.volume_max, b.observed.mute))
                {
                    Some((mut vol, vol_max, mute)) => {
                        let label = if mute {
                            "🔇"
                        } else {
                            volume_label(vol, vol_max)
                        };
                        if ui.label(label).clicked() {
                            core.mpv_handler.toggle_mute();
                        }
                        ui.style_mut().spacing.slider_width = 160.0;
                        let re = ui.add(egui::Slider::new(&mut vol, 0..=vol_max));
                        if re.changed() {
                            core.mpv_handler
                                .ipc(|b| b.set_volume(vol))
                                .err_popup("Volume change error", modal);
                        }
                    }
                    None => {
                        ui.label(volume_label(core.cfg.volume, 150));
                        ui.add(egui::Slider::new(&mut core.cfg.volume, 0..=150));
                    }
                }
            });
            ui.group(|ui| {
                ui.label("⏩");
                match core.mpv_handler.ipc(|b| b.observed.speed) {
                    Some(mut speed) => {
                        ui.style_mut().spacing.slider_width = 160.0;
                        let re = ui.add(egui::Slider::new(&mut speed, 0.3..=2.0).max_decimals(2));
                        if re.changed() {
                            core.mpv_handler
                                .ipc(|b| b.set_speed(speed))
                                .err_popup("Speed change error", modal);
                        }
                    }
                    None => {
                        ui.add(egui::Slider::new(&mut core.cfg.speed, 0.3..=2.0).max_decimals(2));
                    }
                }
            });
            if ui
                .selectable_label(core.cfg.video, "📽️")
                .on_hover_text("video")
                .clicked()
            {
                core.cfg.video ^= true;
                core.mpv_handler
                    .ipc(|b| b.set_video(core.cfg.video))
                    .err_popup("Video set error", modal);
            }
        });
        ui.horizontal(|ui| {
            if let Some(mut info) = core.mpv_handler.time_info() {
                let re = ui.label(format!(
                    "{}/{}",
                    FfmpegTimeFmt(info.pos),
                    FfmpegTimeFmt(info.duration)
                ));
                re.context_menu(|ui| {
                    self.time_label_context_menu(core, modal, ui, &info);
                });
                ui.style_mut().spacing.slider_width = ui.available_width();
                let seekable = core
                    .mpv_handler
                    .ipc(|b| b.observed.seekable)
                    .unwrap_or(false);
                if seekable {
                    let mut re = ui.add(
                        egui::Slider::new(&mut info.pos, 0.0..=info.duration)
                            .show_value(false)
                            .trailing_fill(true),
                    );
                    if let Some(ratio) = re.h_pointer_ratio() {
                        // TODO: This is not 100% accurate, unfortunately
                        re = re.on_hover_text_at_pointer(
                            FfmpegTimeFmt(info.duration * f64::from(ratio)).to_string(),
                        );
                    }
                    if re.drag_stopped() {
                        core.seek(info.pos).err_popup("Seek error", modal);
                    }
                } else {
                    let progress = info.pos / info.duration;
                    ui.add(
                        egui::ProgressBar::new(progress as f32)
                            .animate(true)
                            .text("Streaming..."),
                    );
                }
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            let re = ui.selectable_value(&mut self.output_source, OutputSource::Mpv, "▶️ Mpv");
            re.context_menu(|ui| {
                if ui.button("Clear").clicked() {
                    core.mpv_handler.mpv_term.reset();
                }
            });
            if re.clicked() {
                core.mpv_handler.active_pty_input = ActivePtyInput::Mpv;
            }
            let mut demux_enabled = true;
            if !core.mpv_handler.demuxer_active() && core.mpv_handler.demux_term.is_empty() {
                demux_enabled = false;
            }
            let tab_name = if core.mpv_handler.demuxer_name.is_empty() {
                "Demuxer"
            } else {
                &core.mpv_handler.demuxer_name
            };
            let re = ui.add_enabled(
                demux_enabled,
                Button::selectable(self.output_source == OutputSource::Demuxer, tab_name),
            );
            re.context_menu(|ui| {
                if ui.button("Clear").clicked() {
                    core.mpv_handler.demux_term.reset();
                }
            });
            if re.on_disabled_hover_text("No active demuxer").clicked() {
                self.output_source = OutputSource::Demuxer;
                core.mpv_handler.active_pty_input = ActivePtyInput::Demuxer;
            };
            ui.selectable_value(&mut self.output_source, OutputSource::Log, "📜 Log");
            ui.separator();
            if let Some(track_count) = core.mpv_handler.ipc(|b| b.observed.track_count) {
                let s = if track_count == 1 { "" } else { "s" };
                ui.label(format!("{track_count} active track{s}"));
            }
            if let Some([playlist_count, playlist_pos]) = core
                .mpv_handler
                .ipc(|b| [b.observed.playlist_count, b.observed.playlist_pos])
                && playlist_count > 1
            {
                ui.separator();
                let pos = playlist_pos + 1;
                ui.label(format!("mpv playlist: {pos}/{playlist_count}"));
                if ui.button(ICO_PREV).clicked() {
                    core.mpv_handler.ipc(Bridge::playlist_prev);
                }
                if ui.button(ICO_NEXT).clicked() {
                    core.mpv_handler.ipc(Bridge::playlist_next);
                }
            }
            if let Some(complex) = core.mpv_handler.ipc(|b| b.observed.lavfi_complex.as_str()) {
                let mut remove = false;
                if !complex.is_empty() {
                    ui.menu_button("🎛️ lavfi-complex filter active 🔽", |ui| {
                        ui.horizontal(|ui| {
                            ui.label("🔹");
                            ui.code(complex);
                            if ui.button("🗑").on_hover_text("Remove").clicked() {
                                remove = true;
                            }
                        });
                    });
                }
                if remove {
                    core.mpv_handler.ipc(|b| b.switch_to_track(1));
                }
            }
            if let Some(mut loop_file) = core.mpv_handler.ipc(|b| b.observed.loop_file)
                && ui
                    .selectable_label(loop_file, "🔁")
                    .on_hover_text("loop")
                    .clicked()
            {
                loop_file ^= true;
                core.mpv_handler.ipc(|b| b.set_loop_file(loop_file));
            }
        });
        ScrollArea::vertical()
            .auto_shrink([false; 2])
            .id_salt("out_scroll")
            .stick_to_bottom(true)
            .show(ui, |ui| {
                let out = match self.output_source {
                    OutputSource::Mpv => core.mpv_handler.mpv_output(),
                    OutputSource::Demuxer => {
                        trim_lines(core.mpv_handler.demux_term.contents_to_string())
                    }
                    OutputSource::Log => LOG.lock().unwrap().clone(),
                };
                let out = TextEdit::multiline(&mut out.as_str())
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Monospace)
                    .show(ui);
                if out.response.clicked()
                    && let Some(range) = out.cursor_range
                {
                    let l_cur = out.galley.layout_from_cursor(range.primary);
                    let row = l_cur.row;
                    // The little audio "handles" are at the beginning of lines,
                    // so let's ignore the later columns, so the user doesn't accidentally
                    // switch tracks when clicking lines that contain --aid bits
                    if l_cur.column > CharIndex(18) {
                        return;
                    }
                    if let Some(line) = core.mpv_handler.mpv_output().lines().nth(row)
                        && let Some(range) = line.find_token_after("--aid=")
                    {
                        let track_num: u64 = line[range].parse().unwrap();
                        let [ctrl, shift] =
                            ui.input(|inp| [inp.modifiers.ctrl, inp.modifiers.shift]);
                        if shift {
                            core.mpv_handler.ipc(|b| b.mix_t1_with_track(track_num));
                        } else if ctrl {
                            if let Some(Err(e)) =
                                core.mpv_handler.ipc(|b| b.remove_track(track_num))
                            {
                                modal.error("Error removing track", e);
                            }
                        } else {
                            core.mpv_handler.ipc(|b| b.switch_to_track(track_num));
                        }
                    }
                }
                // Weird hack to make PTY interaction work even if the TextEdit was clicked.
                // Normally, the `TextEdit` is interested in keyboard events even in the
                // "immutable" mode, which is not what we want.
                // But unconditionally surrendering focus also deselects, so we first check if
                // nothing is being selected.
                if out
                    .cursor_range
                    .is_none_or(|range| range.primary == range.secondary)
                {
                    out.response.surrender_focus();
                }
            });
        self.filter_changed = false;
        core.song_change = false;
    }

    fn time_label_context_menu(
        &mut self,
        core: &mut Core,
        modal: &mut ModalPopup,
        ui: &mut egui::Ui,
        info: &crate::mpv_handler::TimeInfo,
    ) {
        ui.menu_button("A-B loop", |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            let mut ab_changed = false;
            ui.horizontal(|ui| {
                ui.label("A");
                ab_changed |= ui.add(egui::DragValue::new(&mut self.ab_loop_a)).changed();
                if ui.button("now").clicked() {
                    self.ab_loop_a = info.pos;
                    ab_changed = true;
                }
                if ui.button("jump").clicked() {
                    core.mpv_handler
                        .ipc(|b| b.seek(self.ab_loop_a))
                        .err_popup("Error jumping", modal);
                }
            });
            ui.horizontal(|ui| {
                ui.label("B");
                ab_changed |= ui.add(egui::DragValue::new(&mut self.ab_loop_b)).changed();
                if ui.button("now").clicked() {
                    self.ab_loop_b = info.pos;
                    ab_changed = true;
                }
                if ui.button("jump").clicked() {
                    core.mpv_handler
                        .ipc(|b| b.seek(self.ab_loop_b))
                        .err_popup("Error jumping", modal);
                }
            });
            if ui.button("Set").clicked() || ab_changed {
                core.mpv_handler
                    .ipc(|b| b.set_ab_loop(Some(self.ab_loop_a), Some(self.ab_loop_b)))
                    .err_popup("Error setting A-B loop", modal);
            }
            if let Some((Some(a), Some(b))) = core.mpv_handler.ab_loop() {
                if ui.button("Unset").clicked() {
                    core.mpv_handler
                        .ipc(|b| b.set_ab_loop(None, None))
                        .err_popup("Error unsetting A-B loop", modal);
                }
                ui.label(format!(
                    "Current a-b loop\n{}-{}",
                    FfmpegTimeFmt(a),
                    FfmpegTimeFmt(b)
                ));
            }
        });
    }

    fn index_of_selected_song_in_filtered(&self, core: &Core) -> Option<usize> {
        self.filtered_entries
            .iter()
            .position(|en| *en == core.selected_song)
    }
    pub fn apply_colorix_theme(&mut self, theme: Option<&[[u8; 3]; 12]>, ctx: &Context) {
        if let Some(theme) = theme {
            self.colorix = Some(Colorix::global(
                ctx,
                std::array::from_fn(|i| ThemeColor::Custom(theme[i])),
            ));
        }
    }

    fn configure(&mut self, cfg: &Config) {
        self.file_dialog.storage_mut().pinned_folders = cfg.pinned_folders.clone();
        self.file_dialog.config_mut().default_folder_icon = "📁".into();
        self.file_dialog.config_mut().device_icon = "💽".into();
        self.file_dialog.config_mut().labels.open_button = "📂 Open".into();
    }
}

fn playlist_row_h(ui: &egui::Ui) -> f32 {
    ui.text_style_height(&egui::TextStyle::Body)
}

fn volume_label(vol: u8, max: u8) -> &'static str {
    if vol == 0 || max == 0 {
        return "🔇";
    }
    let ratio = vol as f64 / max as f64;
    match ratio {
        0.0..0.3 => "🔈",
        0.3..0.6 => "🔉",
        0.6..0.8 => "🔊",
        _ => "📣",
    }
}

impl PlaylistBehavior {
    fn label(&self) -> &'static str {
        match self {
            Self::Stop => "Stop",
            Self::Continue => "Continue",
            Self::RepeatOne => "Repeat one",
            Self::RepeatPlaylist => "Repeat playlist",
        }
    }
}

fn playlist_row_y_pos(row: usize, row_h: f32) -> f32 {
    // Try to nudge the position a little bit towards the center
    // so it's not at the very top
    let y_off = row_h * 2.0;
    // Row height + spacing
    // FIXME: Hacky hardcoded number
    let real_row_h = row_h + 4.0;
    row as f32 * real_row_h - y_off
}

fn xdg_open_path(path: &Path) {
    let _ = Command::new("xdg-open").arg(path).status();
}
