use crate::ipc::ObservedProps;

pub trait Property {
    const NAME: &'static str;
    type Value;
}

pub trait PropValue {
    fn to_json(&self) -> serde_json::Value;
}

impl PropValue for f64 {
    fn to_json(&self) -> serde_json::Value {
        (*self).into()
    }
}

impl PropValue for u64 {
    fn to_json(&self) -> serde_json::Value {
        (*self).into()
    }
}

impl PropValue for bool {
    fn to_json(&self) -> serde_json::Value {
        (*self).into()
    }
}

impl PropValue for Option<f64> {
    fn to_json(&self) -> serde_json::Value {
        match self {
            &Some(num) => num.into(),
            None => "no".into(),
        }
    }
}

impl PropValue for Option<&'static str> {
    fn to_json(&self) -> serde_json::Value {
        match self {
            &Some(val) => val.into(),
            None => "no".into(),
        }
    }
}

impl PropValue for String {
    fn to_json(&self) -> serde_json::Value {
        serde_json::Value::from(self.clone())
    }
}

macro_rules! decl_property {
    ($tyname:ident, $attrname:literal, $valty:ty) => {
        pub enum $tyname {}

        impl Property for $tyname {
            const NAME: &'static str = $attrname;
            type Value = $valty;
        }
    };
}

macro_rules! decl_properties {
    ($($tyname:ident, $attrname:literal, $valty:ty;)*) => {
        $(
            decl_property!($tyname, $attrname, $valty);
        )*
    };
}

decl_properties! {
    Volume, "volume", f64;
    VolumeMax, "volume-max", f64;
    Speed, "speed", f64;
    Pause, "pause", bool;
    Mute, "mute", bool;
    TimePos, "time-pos", f64;
    Duration, "duration", f64;
    Video, "vid", Option<&'static str>;
    AbLoopA, "ab-loop-a", Option<f64>;
    AbLoopB, "ab-loop-b", Option<f64>;
    LavfiComplex, "lavfi-complex", String;
    Aid, "aid", u64;
    LoopFile, "loop-file", Option<&'static str>;
    TrackListCount, "track-list/count", u64;
    PlaylistPos, "playlist-pos", Option<u64>;
    PlaylistCount, "playlist-count", u64;
    Seekable, "seekable", bool;
    HrSeek, "hr-seek", HrSeekValue;
}

pub trait PropertySetObserved: Property {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()>;
}

impl PropertySetObserved for Speed {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.speed = Some(data.as_f64()?);
        Some(())
    }
}

impl PropertySetObserved for Volume {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.volume = Some(data.as_f64()? as u8);
        Some(())
    }
}
impl PropertySetObserved for VolumeMax {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.volume_max = data.as_f64()? as u8;
        Some(())
    }
}
impl PropertySetObserved for Duration {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.duration = data.as_f64()?;
        Some(())
    }
}
impl PropertySetObserved for TimePos {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.time_pos = data.as_f64()?;
        Some(())
    }
}
impl PropertySetObserved for AbLoopA {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.ab_loop_a = data.as_f64();
        Some(())
    }
}
impl PropertySetObserved for AbLoopB {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.ab_loop_b = data.as_f64();
        Some(())
    }
}
impl PropertySetObserved for TrackListCount {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.track_count = data.as_u64()? as u8;
        Some(())
    }
}
impl PropertySetObserved for LavfiComplex {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.lavfi_complex = data.as_str()?.to_owned();
        Some(())
    }
}
impl PropertySetObserved for LoopFile {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.loop_file = data.as_str() == Some("inf");
        Some(())
    }
}
impl PropertySetObserved for PlaylistCount {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.playlist_count = data.as_u64()?;
        Some(())
    }
}
impl PropertySetObserved for PlaylistPos {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        // If position is negative (-1), the playlist position is not set
        observed.playlist_pos = data.as_i64().and_then(|pos| pos.try_into().ok());
        Some(())
    }
}
impl PropertySetObserved for Seekable {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.seekable = data.as_bool()?;
        Some(())
    }
}
impl PropertySetObserved for Mute {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.mute = Some(data.as_bool()?);
        Some(())
    }
}
impl PropertySetObserved for Pause {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.paused = Some(data.as_bool()?);
        Some(())
    }
}
impl PropertySetObserved for HrSeek {
    fn set_observed(data: &serde_json::Value, observed: &mut ObservedProps) -> Option<()> {
        observed.hr_seek = HrSeekValue::from_str(data.as_str()?);
        Some(())
    }
}

#[derive(Default)]
pub enum HrSeekValue {
    No,
    Absolute,
    #[default]
    Default,
    Yes,
}
impl HrSeekValue {
    pub(crate) fn from_str(str: &str) -> Self {
        match str {
            "no" => Self::No,
            "absolute" => Self::Absolute,
            "default" => Self::Default,
            "yes" | "always" => Self::Yes,
            _ => panic!("Invalid value for hr-seek: {str}"),
        }
    }
}

impl PropValue for HrSeekValue {
    fn to_json(&self) -> serde_json::Value {
        let s = match self {
            Self::No => "no",
            Self::Absolute => "absolute",
            Self::Default => "default",
            Self::Yes => "yes",
        };
        s.into()
    }
}

for_each_ident::make!(
    pub(crate) each_observable,
    [
        Speed,
        Volume,
        VolumeMax,
        TimePos,
        Duration,
        AbLoopA,
        AbLoopB,
        TrackListCount,
        LavfiComplex,
        LoopFile,
        PlaylistPos,
        PlaylistCount,
        Seekable,
        Mute,
        Pause,
    ]
);
