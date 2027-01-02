use {
    super::{ModalPopup, PlaylistBehavior, playlist::Playlist},
    crate::{
        config::{Config, CustomDemuxerEntry, PredicateSliceExt},
        ipc::{Bridge, sock_path},
        logln,
        mpv_handler::{CustomDemuxer, MpvHandler},
        util::result_ext::ResultModalExt,
    },
    std::{
        ffi::OsStr,
        path::{Path, PathBuf},
    },
};

pub struct Core {
    pub(crate) cfg: Config,
    pub(crate) playlist: Playlist,
    pub(crate) selected_song: usize,
    pub(crate) mpv_handler: MpvHandler,
    pub(super) playlist_behavior: PlaylistBehavior,
    /// This is `true` when the user has initiated a stop, rather than just mpv exiting
    pub(super) user_stopped: bool,
    /// True if a method of AppState caused the song to be changed
    ///
    /// We can use this to scroll to the changed song in the ui for example.
    pub(super) song_change: bool,
    /// We also keep track of which path we're playing, so we can recalculate
    /// its index in the playlist, if needed.
    pub(crate) played_path: Option<PathBuf>,
}

pub struct PlayArgs<'p> {
    pub path: &'p Path,
    pub second_path: Option<&'p Path>,
    pub demuxer_en: Option<CustomDemuxerEntry>,
}

impl Core {
    pub(crate) fn start_scan(&mut self) {
        self.playlist.start_folder_scan(&self.cfg);
    }
    pub(crate) fn play_selected_song(&mut self, modal: &mut ModalPopup) {
        let Some(path) = self.playlist.path_at_index(self.selected_song) else {
            return;
        };
        let demuxer_en = self
            .cfg
            .custom_demuxers
            .iter()
            .find(|en| en.predicates.find_predicate_match(&path))
            .cloned();
        let second_path = self.playlist.second_path_at_index(self.selected_song);
        let args = PlayArgs {
            path: &path,
            second_path: second_path.as_deref(),
            demuxer_en,
        };
        self.play_song_with_demuxer(args, modal);
    }
    pub(crate) fn play_song_with_demuxer(&mut self, args: PlayArgs, modal: &mut ModalPopup) {
        self.save_mpv_values_to_cfg();
        self.user_stopped = false;
        self.played_path = Some(
            args.path
                .strip_prefix(&self.playlist.root_path)
                .unwrap()
                .to_owned(),
        );

        let vol_arg = format!("--volume={}", self.cfg.volume);
        let speed_arg = format!("--speed={}", self.cfg.speed);
        let sock_path = sock_path().unwrap();
        let sock_arg = format!("--input-ipc-server={sock_path}");
        let mut mpv_args = vec![
            args.path.as_ref(),
            sock_arg.as_ref(),
            vol_arg.as_ref(),
            speed_arg.as_ref(),
        ];
        if !self.cfg.video {
            mpv_args.push("--no-video".as_ref());
        }
        let demuxer = match &args.demuxer_en {
            Some(en) => {
                mpv_args.remove(0);
                mpv_args.extend(en.extra_mpv_args.iter().map(<_ as AsRef<OsStr>>::as_ref));
                Some(CustomDemuxer::from_entry(en, args.path.as_ref()))
            }
            None => None,
        };
        crate::app::LOG.lock().unwrap().clear();
        logln!("Mpv args: {mpv_args:?}");
        if let Err(e) = self.mpv_handler.play_music("mpv", mpv_args, demuxer) {
            modal.error("Play error", format!("{e:?}"));
            self.playlist_behavior = PlaylistBehavior::Stop;
        }
        if let Some(second_path) = args.second_path {
            self.mpv_handler.ipc(|ipc| {
                // Defer adding the second track to after first file is loaded
                let second_path = second_path.to_path_buf();
                ipc.defer_op("property-change", move |ipc| {
                    // Looks like start-file event can be missed sometimes.
                    // I have no idea why.
                    // So as a workaround, we rely on the observed track count to know
                    // that the file has been loaded.
                    if ipc.observed.track_count == 1 {
                        let _ = ipc.add_audio(second_path.to_str().unwrap());
                        true
                    } else {
                        false
                    }
                });
            });
        }
    }
    pub fn play_prev(&mut self, modal: &mut ModalPopup) {
        if self.selected_song == 0 {
            self.selected_song = self.playlist.len() - 1;
        } else {
            self.selected_song -= 1;
        }
        self.play_selected_song(modal);
        self.song_change = true;
    }

    pub fn play_next(&mut self, modal: &mut ModalPopup) {
        self.selected_song += 1;
        if self.selected_song >= self.playlist.len() {
            self.selected_song = 0;
        }
        self.play_selected_song(modal);
        self.song_change = true;
    }

    pub fn stop_music(&mut self) {
        self.save_mpv_values_to_cfg();
        self.mpv_handler.stop_music();
        self.user_stopped = true;
    }

    pub(super) fn save_mpv_values_to_cfg(&mut self) {
        self.mpv_handler.ipc(|b| {
            if let Some(vol) = b.observed.volume {
                self.cfg.volume = vol;
            }
            if let Some(speed) = b.observed.speed {
                self.cfg.speed = speed;
            }
        });
    }

    /// Plays the selected song, or toggles the pause state if already playing
    pub fn play_or_toggle_pause(&mut self, modal: &mut ModalPopup) {
        if self.mpv_handler.active() {
            self.mpv_handler
                .ipc(Bridge::toggle_pause)
                .err_popup("IPC error", modal);
        } else {
            self.play_selected_song(modal);
        }
    }

    pub(super) fn handle_mpv_not_active(&mut self, modal: &mut ModalPopup) {
        if self.user_stopped {
            return;
        }
        if !self.mpv_handler.active() {
            match self.playlist_behavior {
                PlaylistBehavior::Stop => return,
                PlaylistBehavior::Continue => {
                    if self.selected_song + 1 < self.playlist.len() {
                        self.selected_song += 1;
                    } else {
                        return;
                    }
                }
                PlaylistBehavior::RepeatOne => {}
                PlaylistBehavior::RepeatPlaylist => {
                    self.selected_song += 1;
                    if self.selected_song >= self.playlist.len() {
                        self.selected_song = 0;
                    }
                }
            }
            // If we reached this point, we can take this as the song having been changed
            self.song_change = true;
            self.play_selected_song(modal);
        }
    }

    pub(crate) fn seek(&mut self, pos: f64) -> anyhow::Result<()> {
        self.mpv_handler.ipc(|b| b.seek(pos)).unwrap_or(Ok(()))
    }

    pub(crate) fn handle_event(&mut self, event: crate::ipc::IpcEvent) {
        match event {
            crate::ipc::IpcEvent::EndFile => {
                self.save_mpv_values_to_cfg();
            }
        }
    }
}
