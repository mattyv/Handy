//! Temporary per-channel attenuation of the default Linux output.
use serde_json::Value;
use std::process::Command;

#[derive(Debug, Clone, PartialEq)]
struct Sink {
    name: String,
    index: u64,
    // The server-assigned object serial prevents restoring to an index reused
    // after a device is removed. Without one, decline to change the volume.
    serial: String,
    muted: bool,
    volumes: Vec<u64>,
}

fn parse_sink(default: &str, sinks: &Value) -> Option<Sink> {
    let sink = sinks
        .as_array()?
        .iter()
        .find(|s| s["name"].as_str() == Some(default))?;
    let serial = sink["properties"]["object.serial"].as_str()?.to_owned();
    let channels = sink["channel_map"].as_str()?;
    let volumes = channels
        .split(',')
        .map(|channel| sink["volume"][channel.trim()]["value"].as_u64())
        .collect::<Option<Vec<_>>>()?;
    if volumes.is_empty() || serial.is_empty() {
        return None;
    }
    Some(Sink {
        name: default.to_owned(),
        index: sink["index"].as_u64()?,
        serial,
        muted: sink["mute"].as_bool()?,
        volumes,
    })
}

trait Backend {
    fn read(&self) -> Option<Sink>;
    fn set(&self, sink: &Sink, volumes: &[u64]) -> bool;
    fn read_original(&self, _sink: &Sink) -> Option<Sink> {
        self.read()
    }
    fn factor(&self, percent: u8) -> f64 {
        percent as f64 / 100.0
    }
    fn matches(&self, a: &[u64], b: &[u64]) -> bool {
        a == b
    }
    fn supports(&self, _volumes: &[u64], _applied: &[u64]) -> bool {
        true
    }
}

struct PipeWire;
impl Backend for PipeWire {
    fn read(&self) -> Option<Sink> {
        let out = Command::new("timeout")
            .args(["--signal=TERM", "--kill-after=1s", "2s", "pw-dump"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        parse_pipewire(&serde_json::from_slice(&out.stdout).ok()?)
    }
    fn read_original(&self, sink: &Sink) -> Option<Sink> {
        let out = Command::new("timeout")
            .args(["--signal=TERM", "--kill-after=1s", "2s", "pw-dump"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        parse_pipewire_named(&serde_json::from_slice(&out.stdout).ok()?, &sink.name)
    }
    // PipeWire channel volumes are linear amplitude, while system volume
    // controls display their cube root.
    fn factor(&self, percent: u8) -> f64 {
        (percent as f64 / 100.0).powi(3)
    }
    fn matches(&self, a: &[u64], b: &[u64]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= 2)
    }
    fn supports(&self, volumes: &[u64], _applied: &[u64]) -> bool {
        // WirePlumber's scalar control sets every channel to the same level.
        // Do not destroy a user's existing channel balance.
        let balanced = volumes
            .first()
            .is_some_and(|first| volumes.iter().all(|volume| volume == first));
        if !balanced {
            log::warn!("Skipping headphone ducking: output channels have unequal volumes");
        }
        balanced
    }
    fn set(&self, sink: &Sink, volumes: &[u64]) -> bool {
        // wpctl uses the cubic volume scale and applies it to the selected
        // sink through WirePlumber, including hardware-backed device routes.
        let Some(max) = volumes.iter().max() else {
            return false;
        };
        let volume = (*max as f64 / 1_000_000.0).cbrt();
        Command::new("timeout")
            .args(["--signal=TERM", "--kill-after=1s", "2s", "wpctl"])
            .args(["set-volume", &sink.index.to_string(), &volume.to_string()])
            .output()
            .is_ok_and(|o| o.status.success())
    }
}

fn parse_pipewire(snapshot: &Value) -> Option<Sink> {
    let objects = snapshot.as_array()?;
    let metadata = objects.iter().find(|o| {
        o["type"] == "PipeWire:Interface:Metadata" && o["props"]["metadata.name"] == "default"
    })?;
    let entry = metadata["metadata"]
        .as_array()?
        .iter()
        .find(|m| m["subject"] == 0 && m["key"] == "default.audio.sink")?;
    let value = if let Some(s) = entry["value"].as_str() {
        serde_json::from_str::<Value>(s).ok()?
    } else {
        entry["value"].clone()
    };
    let name = value["name"].as_str()?;
    parse_pipewire_named(snapshot, name)
}

fn parse_pipewire_named(snapshot: &Value, name: &str) -> Option<Sink> {
    let objects = snapshot.as_array()?;
    let node = objects.iter().find(|o| {
        o["type"] == "PipeWire:Interface:Node"
            && o["info"]["props"]["node.name"] == name
            && o["info"]["props"]["media.class"] == "Audio/Sink"
    })?;
    let props = node["info"]["params"]["Props"]
        .as_array()?
        .iter()
        .find(|p| p["channelVolumes"].is_array())?;
    let volumes = props["channelVolumes"]
        .as_array()?
        .iter()
        .map(|v| {
            let n = v.as_f64()?;
            if !n.is_finite() || !(0.0..=10.0).contains(&n) {
                return None;
            }
            Some((n * 1_000_000.0).round() as u64)
        })
        .collect::<Option<Vec<_>>>()?;
    if volumes.is_empty() {
        return None;
    }
    let serial = &node["info"]["props"]["object.serial"];
    let serial = serial
        .as_str()
        .map(str::to_owned)
        .or_else(|| serial.as_u64().map(|n| n.to_string()))?;
    Some(Sink {
        name: name.to_owned(),
        index: node["id"].as_u64()?,
        serial,
        muted: props["mute"].as_bool()?,
        volumes,
    })
}

struct Pactl;
impl Backend for Pactl {
    fn read(&self) -> Option<Sink> {
        let default = Command::new("timeout")
            .args(["--signal=TERM", "--kill-after=1s", "2s", "pactl"])
            .arg("get-default-sink")
            .output()
            .ok()?;
        if !default.status.success() {
            return None;
        }
        let default = std::str::from_utf8(&default.stdout).ok()?.trim();
        let list = Command::new("timeout")
            .args(["--signal=TERM", "--kill-after=1s", "2s", "pactl"])
            .args(["--format=json", "list", "sinks"])
            .output()
            .ok()?;
        if !list.status.success() {
            return None;
        }
        parse_sink(default, &serde_json::from_slice(&list.stdout).ok()?)
    }
    fn read_original(&self, sink: &Sink) -> Option<Sink> {
        let list = Command::new("timeout")
            .args(["--signal=TERM", "--kill-after=1s", "2s", "pactl"])
            .args(["--format=json", "list", "sinks"])
            .output()
            .ok()?;
        if !list.status.success() {
            return None;
        }
        parse_sink(&sink.name, &serde_json::from_slice(&list.stdout).ok()?)
    }
    fn set(&self, sink: &Sink, volumes: &[u64]) -> bool {
        Command::new("timeout")
            .args(["--signal=TERM", "--kill-after=1s", "2s", "pactl"])
            .args(["set-sink-volume", &sink.name])
            .args(volumes.iter().map(u64::to_string))
            .output()
            .is_ok_and(|o| o.status.success())
    }
}

#[derive(Debug)]
pub(super) struct Ducking {
    original: Sink,
    applied: Vec<u64>,
    pipewire: bool,
}
impl Ducking {
    pub(super) fn apply(percent: u8) -> Option<Self> {
        if let Some(original) = PipeWire.read() {
            Self::apply_snapshot(&PipeWire, percent, original).map(|mut d| {
                d.pipewire = true;
                d
            })
        } else {
            Self::apply_with(&Pactl, percent)
        }
    }
    fn apply_with(backend: &impl Backend, percent: u8) -> Option<Self> {
        if percent > 100 {
            return None;
        }
        let original = backend.read()?;
        Self::apply_snapshot(backend, percent, original)
    }
    fn apply_snapshot(backend: &impl Backend, percent: u8, original: Sink) -> Option<Self> {
        if percent > 100 {
            return None;
        }
        if original.muted {
            return None;
        }
        let applied: Vec<_> = original
            .volumes
            .iter()
            .map(|v| (*v as f64 * backend.factor(percent)).round() as u64)
            .collect();
        if applied == original.volumes
            || !backend.supports(&original.volumes, &applied)
            || !backend.set(&original, &applied)
        {
            return None;
        }
        // Use the sink's actual read-back as the baseline: hardware may
        // quantize the requested value. An adjustment made in the small window
        // between our write and this read cannot be distinguished from that
        // quantization; later adjustments are preserved during restore.
        let applied = match backend.read_original(&original) {
            Some(current)
                if current.name == original.name
                    && current.index == original.index
                    && current.serial == original.serial
                    && current.volumes.len() == applied.len()
                    && current
                        .volumes
                        .iter()
                        .zip(&original.volumes)
                        .all(|(actual, before)| actual <= before)
                    && current.volumes != original.volumes =>
            {
                current.volumes
            }
            Some(current)
                if current.name == original.name
                    && current.index == original.index
                    && current.serial == original.serial
                    && current.volumes == original.volumes =>
            {
                return None
            }
            _ => {
                log::warn!("Could not confirm ducked output volume; retaining requested baseline");
                applied
            }
        };
        Some(Self {
            original,
            applied,
            pipewire: false,
        })
    }
    pub(super) fn restore(self) {
        if self.pipewire {
            self.restore_with(&PipeWire);
        } else {
            self.restore_with(&Pactl);
        }
    }
    fn restore_with(self, backend: &impl Backend) {
        for attempt in 0..2 {
            let Some(current) = backend.read_original(&self.original) else {
                log::warn!(
                    "Could not read ducked output on restore (attempt {})",
                    attempt + 1
                );
                continue;
            };
            if current.name != self.original.name
                || current.index != self.original.index
                || current.serial != self.original.serial
            {
                log::warn!("Ducked output identity changed; volume was not restored");
                return;
            }
            if !backend.matches(&current.volumes, &self.applied) {
                log::warn!("Ducked output volume changed; preserving the current volume");
                return;
            }
            if backend.set(&self.original, &self.original.volumes) {
                return;
            }
            log::warn!("Could not restore ducked output (attempt {})", attempt + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    struct Mock(RefCell<Option<Sink>>, bool);
    impl Backend for Mock {
        fn read(&self) -> Option<Sink> {
            self.0.borrow().clone()
        }
        fn set(&self, _: &Sink, volumes: &[u64]) -> bool {
            if !self.1 {
                return false;
            }
            self.0.borrow_mut().as_mut().unwrap().volumes = volumes.to_vec();
            true
        }
    }
    fn sink() -> Sink {
        Sink {
            name: "sink".into(),
            index: 1,
            serial: "7".into(),
            muted: false,
            volumes: vec![10000, 20000],
        }
    }
    #[test]
    fn restores_only_unchanged_original_device() {
        let backend = Mock(RefCell::new(Some(sink())), true);
        let duck = Ducking::apply_with(&backend, 25).unwrap();
        assert_eq!(backend.read().unwrap().volumes, vec![2500, 5000]);
        duck.restore_with(&backend);
        assert_eq!(backend.read().unwrap(), sink());
        let duck = Ducking::apply_with(&backend, 25).unwrap();
        backend.0.borrow_mut().as_mut().unwrap().volumes[0] = 900;
        duck.restore_with(&backend);
        assert_eq!(backend.read().unwrap().volumes[0], 900);
        let duck = Ducking::apply_with(&backend, 25).unwrap();
        backend.0.borrow_mut().as_mut().unwrap().serial = "8".into();
        let before = backend.read();
        duck.restore_with(&backend);
        assert_eq!(backend.read(), before);
    }
    #[test]
    fn failure_and_muted_do_not_restore() {
        let backend = Mock(RefCell::new(Some(sink())), false);
        assert!(Ducking::apply_with(&backend, 25).is_none());
        assert_eq!(backend.read().unwrap(), sink());
        let backend = Mock(
            RefCell::new(Some(Sink {
                muted: true,
                ..sink()
            })),
            true,
        );
        assert!(Ducking::apply_with(&backend, 25).is_none());
        assert!(Ducking::apply_with(&backend, 101).is_none());
    }
    #[test]
    fn pipewire_declines_imbalanced_channels() {
        assert!(PipeWire.supports(&[100, 100], &[0, 0]));
        assert!(!PipeWire.supports(&[100, 101], &[10, 10]));
        assert!(!PipeWire.supports(&[100, 101], &[0, 0]));
        assert!(!PipeWire.supports(&[], &[]));
    }

    #[test]
    fn restore_handles_rounding_and_temporary_read_failure() {
        let backend = Mock(RefCell::new(Some(sink())), true);
        let duck = Ducking::apply_with(&backend, 25).unwrap();
        let changed = backend.0.borrow_mut().take().unwrap();
        // A failed read cannot address a device; the state stays untouched.
        assert!(backend.read_original(&sink()).is_none());
        *backend.0.borrow_mut() = Some(changed);
        duck.restore_with(&backend);
        assert_eq!(backend.read().unwrap(), sink());
        assert!(PipeWire.matches(&[100, 200], &[102, 198]));
        assert!(!PipeWire.matches(&[100, 200], &[103, 200]));
    }
    #[test]
    fn restore_retries_failed_reads_and_writes() {
        struct Flaky {
            current: RefCell<Sink>,
            read_failures: Cell<usize>,
            write_failures: Cell<usize>,
        }
        impl Backend for Flaky {
            fn read(&self) -> Option<Sink> {
                let failures = self.read_failures.get();
                if failures > 0 {
                    self.read_failures.set(failures - 1);
                    None
                } else {
                    Some(self.current.borrow().clone())
                }
            }
            fn set(&self, _: &Sink, volumes: &[u64]) -> bool {
                let failures = self.write_failures.get();
                if failures > 0 {
                    self.write_failures.set(failures - 1);
                    false
                } else {
                    self.current.borrow_mut().volumes = volumes.to_vec();
                    true
                }
            }
        }
        for fail_read in [true, false] {
            let backend = Flaky {
                current: RefCell::new(sink()),
                read_failures: Cell::new(0),
                write_failures: Cell::new(0),
            };
            let duck = Ducking::apply_with(&backend, 25).unwrap();
            if fail_read {
                backend.read_failures.set(1);
            } else {
                backend.write_failures.set(1);
            }
            duck.restore_with(&backend);
            assert_eq!(*backend.current.borrow(), sink());
        }
    }

    #[test]
    fn quantized_readback_and_default_switch_restore_original_sink() {
        struct Quantized {
            original: RefCell<Sink>,
            default_changed: Cell<bool>,
            writes: Cell<usize>,
        }
        impl Backend for Quantized {
            fn read(&self) -> Option<Sink> {
                if self.default_changed.get() {
                    Some(Sink {
                        name: "new".into(),
                        index: 2,
                        serial: "8".into(),
                        ..sink()
                    })
                } else {
                    Some(self.original.borrow().clone())
                }
            }
            fn read_original(&self, _: &Sink) -> Option<Sink> {
                Some(self.original.borrow().clone())
            }
            fn set(&self, _: &Sink, volumes: &[u64]) -> bool {
                let writes = self.writes.get();
                self.writes.set(writes + 1);
                self.original.borrow_mut().volumes = if writes == 0 {
                    volumes.iter().map(|v| v / 1000 * 1000).collect()
                } else {
                    volumes.to_vec()
                };
                true
            }
        }
        let backend = Quantized {
            original: RefCell::new(sink()),
            default_changed: Cell::new(false),
            writes: Cell::new(0),
        };
        let duck = Ducking::apply_with(&backend, 25).unwrap();
        assert_eq!(backend.original.borrow().volumes, vec![2000, 5000]);
        backend.default_changed.set(true);
        duck.restore_with(&backend);
        assert_eq!(*backend.original.borrow(), sink());
        assert_eq!(backend.read().unwrap().name, "new");
    }

    #[test]
    fn boundary_percentages_are_safe() {
        let backend = Mock(RefCell::new(Some(sink())), true);
        assert!(Ducking::apply_with(&backend, 100).is_none());
        let duck = Ducking::apply_with(&backend, 0).unwrap();
        assert_eq!(backend.read().unwrap().volumes, vec![0, 0]);
        duck.restore_with(&backend);
        assert_eq!(backend.read().unwrap(), sink());
    }

    #[test]
    fn parses_pipewire_default_and_channels() {
        let data = serde_json::json!([
            {"type":"PipeWire:Interface:Metadata", "props":{"metadata.name":"default"}, "metadata":[{"subject":0,"key":"default.audio.sink","value":"{\"name\":\"sink\"}"}]},
            {"id":166,"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"sink","media.class":"Audio/Sink","object.serial":13507},"params":{"Props":[{"latencyOffsetNsec":0},{"mute":false,"channelVolumes":[0.174729,0.174729]}]}}}
        ]);
        let sink = parse_pipewire(&data).unwrap();
        assert_eq!(sink.volumes, vec![174729, 174729]);
        assert_eq!(sink.serial, "13507");
        assert_eq!(sink.index, 166);
        assert_eq!(PipeWire.factor(25), 0.015625);
    }
    #[test]
    fn parses_channels_in_map_order() {
        let data = serde_json::json!([{ "name":"sink", "index":1, "properties":{"object.serial":"7"}, "mute":false, "channel_map":"front-right,front-left", "volume":{"front-left":{"value":10000},"front-right":{"value":20000}} }]);
        assert_eq!(
            parse_sink("sink", &data).unwrap().volumes,
            vec![20000, 10000]
        );
        assert!(parse_sink("other", &data).is_none());
    }
}
