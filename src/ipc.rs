//! Interprocess comunication with spawned mpv process

mod command;
pub mod property;

use {
    crate::{
        ipc::{
            command::CycleProperty,
            property::{HrSeekValue, PropertySetObserved as _},
        },
        logln,
        util::result_ext::LogErrExt as _,
    },
    anyhow::Context,
    command::{AudioAdd, Command, ObserveProperty, SetProperty},
    interprocess::local_socket::{
        GenericFilePath, Stream as LocalSocketStream, ToFsName, traits::Stream as _,
    },
    property::{PropValue, Property},
    std::{
        collections::{HashMap, VecDeque},
        env::VarError,
        io::{BufRead as _, BufReader, Write},
        marker::PhantomData,
    },
};

pub enum IpcEvent {
    EndFile,
}

pub struct Bridge {
    ipc_stream: BufReader<LocalSocketStream>,
    pub observed: ObservedProps,
    pub event_queue: VecDeque<IpcEvent>,
    deferred_ops: Vec<DeferredOp>,
}

struct DeferredOp {
    on_event: String,
    fun: Box<dyn Fn(&mut Bridge) -> bool>,
}

/// Observed properties from mpv
///
/// Each must be optional because the property might not have been observed yet
#[derive(Default)]
pub struct ObservedProps {
    pub paused: Option<bool>,
    pub volume: Option<u8>,
    pub volume_max: u8,
    pub speed: Option<f64>,
    pub duration: f64,
    pub time_pos: f64,
    pub ab_loop_a: Option<f64>,
    pub ab_loop_b: Option<f64>,
    pub track_count: u8,
    pub lavfi_complex: String,
    pub loop_file: bool,
    pub playlist_pos: Option<u32>,
    pub playlist_count: u64,
    pub seekable: bool,
    pub mute: Option<bool>,
    pub hr_seek: HrSeekValue,
}

pub fn sock_path() -> Result<String, VarError> {
    std::env::var("XDG_RUNTIME_DIR").map(|s| s + "/mpvfrog.sock")
}

impl Bridge {
    pub fn connect() -> anyhow::Result<Self> {
        let ipc_stream = LocalSocketStream::connect(
            sock_path()
                .context("Couldn't resolve XDG_RUNTIME_DIR")?
                .to_fs_name::<GenericFilePath>()
                .unwrap(),
        )?;
        ipc_stream.set_nonblocking(true)?;
        let mut this = Self {
            ipc_stream: BufReader::new(ipc_stream),
            observed: Default::default(),
            event_queue: Default::default(),
            deferred_ops: Vec::new(),
        };

        property::for_each_observable!(|$prop| {
            this.observe_property::<property::$prop>()?;
        });
        Ok(this)
    }
    pub fn observe_property<T: Property>(&mut self) -> anyhow::Result<()> {
        self.write_command(ObserveProperty::<T>(PhantomData))
    }
    pub fn toggle_pause(&mut self) -> anyhow::Result<()> {
        self.cycle_property::<property::Pause>()?;
        Ok(())
    }
    pub fn toggle_mute(&mut self) -> anyhow::Result<()> {
        self.cycle_property::<property::Mute>()?;
        Ok(())
    }
    fn write_command<C: Command>(&mut self, command: C) -> anyhow::Result<()> {
        let command_json = command.to_command_json();
        let mut serialized = serde_json::to_vec(&command_json).unwrap();
        // Commands need to be terminated with newline
        serialized.push(b'\n');
        self.ipc_stream.get_mut().write_all(&serialized)?;
        Ok(())
    }
    pub fn set_property<P: Property>(&mut self, value: P::Value) -> anyhow::Result<()>
    where
        P::Value: PropValue,
    {
        self.write_command(SetProperty::<P>(value))
    }
    pub fn cycle_property<P: Property>(&mut self) -> anyhow::Result<()> {
        self.write_command(CycleProperty::<P>::default())
    }
    pub fn handle_responses(&mut self) -> anyhow::Result<()> {
        loop {
            let mut buf = String::new();
            match self.ipc_stream.read_line(&mut buf) {
                Ok(amount) => {
                    if amount == 0 {
                        // Assume EOF and return
                        return Ok(());
                    }
                    for line in buf.lines() {
                        self.handle_response_line(line)
                    }
                }
                Err(e) => match e.kind() {
                    std::io::ErrorKind::WouldBlock => return Ok(()),
                    _ => anyhow::bail!("ipc bridge io error: {}", e),
                },
            }
        }
    }
    fn handle_response_line(&mut self, line: &str) {
        match serde_json::from_str::<HashMap<&str, serde_json::Value>>(line) {
            Ok(map) => {
                if let Some(event) = map.get("event") {
                    let event_name = event.as_str().unwrap();
                    let mut deferred_ops = std::mem::take(&mut self.deferred_ops);
                    deferred_ops.retain_mut(|op| {
                        if op.on_event == event_name {
                            let done = (op.fun)(self);
                            !done
                        } else {
                            true
                        }
                    });
                    // Deferred operations might want to defer other operations, thus
                    // pushing to the vec. Add them before swapping back.
                    deferred_ops.append(&mut self.deferred_ops);
                    std::mem::swap(&mut self.deferred_ops, &mut deferred_ops);
                    match event_name {
                        "pause" => self.observed.paused = Some(true),
                        "unpause" => self.observed.paused = Some(false),
                        "property-change" => {
                            let name = map.get("name").unwrap().as_str().unwrap();
                            let Some(data) = map.get("data") else {
                                logln!("data-less property change: {}", name);
                                return;
                            };
                            if self.handle_property_change(name, data).is_none() {
                                logln!(
                                    "Property change handle error `{name}`: Type mismatch. Got {data}"
                                );
                            }
                        }
                        "end-file" => {
                            self.event_queue.push_back(IpcEvent::EndFile);
                        }
                        _ => logln!("Unhandled event: {}", event),
                    }
                }
            }
            Err(e) => {
                logln!("Serialize error: {}", e);
                logln!("Unserialized event: {}", line);
            }
        }
    }
    fn handle_property_change(&mut self, name: &str, data: &serde_json::Value) -> Option<()> {
        macro_rules! match_props {
            ($($prop:ident,)*) => {
                match name {
                    $(
                        property::$prop::NAME => property::$prop::set_observed(data, &mut self.observed)?,
                    )*
                    name => logln!("Unhandled property: {} = {}", name, data),
                }
            };
        }
        property::expand_each_observable!(match_props);
        Some(())
    }
    pub fn set_volume(&mut self, vol: u8) -> anyhow::Result<()> {
        self.set_property::<property::Volume>(vol as f64)
    }
    pub fn set_speed(&mut self, speed: f64) -> anyhow::Result<()> {
        self.set_property::<property::Speed>(speed)
    }
    pub fn seek(&mut self, pos: f64) -> anyhow::Result<()> {
        self.set_property::<property::TimePos>(pos)
    }
    pub fn set_video(&mut self, show: bool) -> anyhow::Result<()> {
        self.set_property::<property::Video>(show.then_some("1"))
    }
    pub fn set_ab_loop(&mut self, a: Option<f64>, b: Option<f64>) -> anyhow::Result<()> {
        self.set_property::<property::AbLoopA>(a)?;
        self.set_property::<property::AbLoopB>(b)
    }
    pub fn add_audio(&mut self, path: &str) -> anyhow::Result<()> {
        self.write_command(AudioAdd(path))?;
        // Wait until we have 2 tracks to set lavfi-complex
        self.defer_op("property-change", |this| {
            if this.observed.track_count == 2 {
                let _ =
                    this.set_property::<property::LavfiComplex>("[aid1] [aid2] amix [ao]".into());
                true
            } else {
                false
            }
        });
        // We need precise seeks to avoid desync
        self.set_property::<property::HrSeek>(HrSeekValue::Yes)
    }

    pub(crate) fn switch_to_track(&mut self, id: u64) -> anyhow::Result<()> {
        self.set_property::<property::LavfiComplex>("".into())?;
        self.set_property::<property::Aid>(id)?;
        Ok(())
    }

    pub(crate) fn set_loop_file(&mut self, loop_file: bool) {
        self.set_property::<property::LoopFile>(if loop_file { Some("inf") } else { None })
            .log_err("Failed to set loop");
    }
    pub fn playlist_prev(&mut self) {
        let _ = self.write_command(command::PlaylistPrev);
    }
    pub fn playlist_next(&mut self) {
        let _ = self.write_command(command::PlaylistNext);
    }
    /// Defer an operation until an event occured
    ///
    /// The function returns true if it's done, and doesn't need to be called anymore
    pub fn defer_op<F>(&mut self, on_event: &str, fun: F)
    where
        F: Fn(&mut Self) -> bool + 'static,
    {
        self.deferred_ops.push(DeferredOp {
            on_event: on_event.into(),
            fun: Box::new(fun),
        });
    }
}
