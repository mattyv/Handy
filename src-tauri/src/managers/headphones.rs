//! Detect the system output we would mute, not Handy's feedback output or microphone.
use serde_json::Value;
use std::process::Command;

pub(super) fn default_output_is_headphones() -> bool {
    if let Some(snapshot) = command_json("pw-dump", &[]) {
        if let Some(headphones) = pipewire_headphones(&snapshot) {
            return headphones;
        }
    }
    // PulseAudio, including systems without the PipeWire CLI tools.
    let Ok(output) = Command::new("pactl").args(["get-default-sink"]).output() else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let name = String::from_utf8_lossy(&output.stdout);
    command_json("pactl", &["--format=json", "list", "sinks"])
        .and_then(|sinks| pulse_headphones(&sinks, name.trim()))
        .unwrap_or(false)
}

fn command_json(program: &str, args: &[&str]) -> Option<Value> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

fn headphone_label(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        let s = s.to_ascii_lowercase();
        s.contains("headphone") || s.contains("headset")
    })
}

fn form_factor(props: &Value) -> Option<bool> {
    let factor = props.get("device.form-factor")?;
    factor.as_str().filter(|s| !s.is_empty())?;
    Some(headphone_label(factor))
}

// PipeWire represents property IDs as either numbers or numeric strings.
fn id(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn pipewire_headphones(snapshot: &Value) -> Option<bool> {
    let objects = snapshot.as_array()?;
    let metadata = objects.iter().find(|o| {
        o["type"] == "PipeWire:Interface:Metadata" && o["props"]["metadata.name"] == "default"
    })?;
    let default = metadata["metadata"]
        .as_array()?
        .iter()
        .find(|m| m["subject"] == 0 && m["key"] == "default.audio.sink")?;
    let decoded;
    let value = if let Some(s) = default["value"].as_str() {
        decoded = serde_json::from_str::<Value>(s).ok()?;
        &decoded
    } else {
        &default["value"]
    };
    let name = value["name"].as_str()?;
    let node = objects.iter().find(|o| {
        o["type"] == "PipeWire:Interface:Node"
            && o["info"]["props"]["node.name"] == name
            && o["info"]["props"]["media.class"] == "Audio/Sink"
    })?;
    let props = &node["info"]["props"];
    let device = id(&props["device.id"]).and_then(|device_id| {
        objects
            .iter()
            .find(|o| o["type"] == "PipeWire:Interface:Device" && id(&o["id"]) == Some(device_id))
    });
    if let Some(device) = device {
        // Only active Route entries count. EnumRoute includes unplugged and
        // inactive headphones, and input routes may describe a headset mic.
        if let (Some(profile), Some(routes)) = (
            id(&props["card.profile.device"]),
            device["info"]["params"]["Route"].as_array(),
        ) {
            if let Some(route) = routes
                .iter()
                .find(|r| r["direction"] == "Output" && id(&r["device"]) == Some(profile))
            {
                if headphone_label(&route["name"]) {
                    return Some(true);
                }
                // Bluetooth routes can be named just "output"; their device
                // form factor carries the headphone/speaker distinction.
                return form_factor(props)
                    .or_else(|| form_factor(&device["info"]["props"]))
                    .or(Some(false));
            }
        }
    }
    // Bluetooth and USB headsets commonly identify their form factor directly.
    // Bluetooth alone is insufficient: Bluetooth speakers must still be muted.
    form_factor(props).or_else(|| form_factor(&device?["info"]["props"]))
}

fn pulse_headphones(sinks: &Value, name: &str) -> Option<bool> {
    let sink = sinks.as_array()?.iter().find(|s| s["name"] == name)?;
    let active = sink["active_port"].as_str();
    if let Some(active) = active.filter(|s| !s.is_empty()) {
        // Prefer the port's explicit type (e.g. Bluetooth's generic output port).
        if let Some(port) = sink["ports"]
            .as_array()
            .and_then(|ports| ports.iter().find(|p| p["name"] == active))
        {
            if port["type"].as_str().is_some_and(|t| t != "Unknown") {
                return Some(headphone_label(&port["type"]));
            }
        }
        if headphone_label(&Value::String(active.to_owned())) {
            return Some(true);
        }
    }
    form_factor(&sink["properties"])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot(route: &str) -> Value {
        json!([
            {"type":"PipeWire:Interface:Metadata", "props":{"metadata.name":"default"},
             "metadata":[{"subject":0,"key":"default.audio.sink","value":{"name":"output"}}]},
            {"type":"PipeWire:Interface:Node", "info":{"props":{
                "node.name":"output","media.class":"Audio/Sink","device.id":"42","card.profile.device":0}}},
            {"id":42,"type":"PipeWire:Interface:Device","info":{"params":{
                "EnumRoute":[{"name":"analog-output-headphones"}],
                "Route":[{"direction":"Input","device":1,"name":"headset-mic"},
                         {"direction":"Output","device":0,"name":route}]}}}
        ])
    }

    #[test]
    fn only_active_output_route_counts() {
        assert_eq!(
            pipewire_headphones(&snapshot("analog-output-headphones")),
            Some(true)
        );
        assert_eq!(
            pipewire_headphones(&snapshot("analog-output-speaker")),
            Some(false)
        );
        assert_eq!(
            pipewire_headphones(&snapshot("[Out] Headphones")),
            Some(true)
        );
    }

    #[test]
    fn bluetooth_form_factor_distinguishes_headsets_from_speakers() {
        let mut data = snapshot("unused");
        for (factor, expected) in [("headset", true), ("headphone", true), ("speaker", false)] {
            data[2]["info"]["props"] = json!({"device.form-factor":factor,"device.api":"bluez5"});
            assert_eq!(pipewire_headphones(&data), Some(expected));
        }
        data[0]["metadata"][0]["value"] = json!("{\"name\":\"output\"}");
        assert_eq!(pipewire_headphones(&data), Some(false));
    }

    #[test]
    fn unknown_output_does_not_disable_muting() {
        assert_eq!(pipewire_headphones(&json!([])), None);
        let mut data = snapshot("analog-output-headphones");
        data[1]["info"]["props"]["node.name"] = json!("other-output");
        assert_eq!(pipewire_headphones(&data), None);
    }

    #[test]
    fn pulse_uses_selected_sink_and_port() {
        let mut sinks = json!([{"name":"output","active_port":"analog-output-speaker",
            "ports":[{"name":"analog-output-headphones","type":"Headphones"},
                     {"name":"analog-output-speaker","type":"Speaker"}]}]);
        assert_eq!(pulse_headphones(&sinks, "output"), Some(false));
        sinks[0]["active_port"] = json!("analog-output-headphones");
        assert_eq!(pulse_headphones(&sinks, "output"), Some(true));
        assert_eq!(pulse_headphones(&sinks, "other"), None);
    }
}
