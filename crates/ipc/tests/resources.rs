//! The `resources` reply as other programs see it. These are the exact
//! documents of docs/ipc.md: a change that breaks one breaks its readers.

use asciimural_ipc::{Resources, VideoState};
use serde_json::{Value, json};

/// Version 3 before GPU memory was reported in detail.
fn before() -> Value {
    json!({
        "daemon": {
            "pid": 42, "cpu_percent": 1.5, "memory_bytes": 1000, "video_driver_bytes": null
        },
        "gpu": "Iris (Vulkan, IntegratedGpu)",
        "software": null,
        "video_bytes": 900,
        "screens": [{
            "id": 1, "name": "DP-1", "wallpaper": null, "renderer": "gpu", "software": false,
            "fps_target": 60.0, "fps": 59.5, "cpu_percent": 0.5, "frame_cpu_ms": 0.1,
            "frame_gpu_ms": null, "video_bytes": 800, "heavy": null
        }]
    })
}

fn now() -> Value {
    let mut value = before();
    value["daemon"]["video_driver_bytes"] = json!(700);
    value["daemon"]["video"] = json!({
        "state": "measured",
        "adapters": [{
            "id": "luid:000000000000b1e4",
            "name": "Iris",
            "source": "dxgi",
            "local": {"used_bytes": 700, "budget_bytes": 5000},
            "non_local": {"used_bytes": 0, "budget_bytes": null}
        }]
    });
    value["screens"][0]["adapter"] =
        json!({"name": "Iris", "backend": "vulkan", "kind": "integrated"});
    value
}

#[test]
fn an_older_daemon_is_understood_and_reads_as_not_reported() {
    let old: Resources = serde_json::from_value(before()).unwrap();
    assert_eq!(old.daemon.video, None);
    assert_eq!(old.screens[0].adapter, None);
    assert_eq!(serde_json::to_value(&old).unwrap(), before());
}

#[test]
fn new_fields_are_additions_and_every_old_one_stays() {
    let resources: Resources = serde_json::from_value(now()).unwrap();
    let written = serde_json::to_value(&resources).unwrap();
    assert_eq!(written, now());
    fn kept(old: &Value, new: &Value, at: &str) {
        match (old, new) {
            (Value::Object(old), Value::Object(new)) => {
                for (key, value) in old {
                    let new = new.get(key).unwrap_or_else(|| panic!("{at}.{key} is gone"));
                    kept(value, new, &format!("{at}.{key}"));
                }
            }
            (Value::Array(old), Value::Array(new)) => {
                old.iter().zip(new).for_each(|(o, n)| kept(o, n, at));
            }
            _ => {}
        }
    }
    kept(&before(), &written, "resources");
    let video = resources.daemon.video.unwrap();
    assert_eq!((video.local(), video.non_local()), (Some(700), Some(0)));
}

#[test]
fn states_have_stable_names_and_only_measured_memory_adds_up() {
    for (name, state) in [
        ("measured", VideoState::Measured),
        ("unsupported", VideoState::Unsupported),
        ("unavailable", VideoState::Unavailable),
    ] {
        assert_eq!(serde_json::to_value(state).unwrap(), json!(name));
        let video: asciimural_ipc::VideoMemory =
            serde_json::from_value(json!({"state": name})).unwrap();
        let zero = (state == VideoState::Measured).then_some(0);
        assert_eq!((video.local(), video.non_local()), (zero, zero), "{name}");
    }
    let mut value = now();
    value["daemon"]["video"]["adapters"][0]["non_local"] = Value::Null;
    let partial: Resources = serde_json::from_value(value).unwrap();
    let video = partial.daemon.video.unwrap();
    assert_eq!((video.local(), video.non_local()), (Some(700), None));
    assert_eq!(
        video.adapters[0].to_string(),
        "Iris: 0 of 0 MiB local · non-local not reported"
    );
}
