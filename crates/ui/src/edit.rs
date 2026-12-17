//! Changes the app makes to `config.toml`. Each edit patches only its own
//! keys, keeping comments and settings it doesn't know about; the daemon
//! validates the result before writing it.

use asciimural_core::asc::{Param, ParamValue};
use asciimural_core::config::{ColorChoice, GpuPreference, MouseMode, RendererMode, ScreenConfig};
use asciimural_core::{Config, Fit};
use toml_edit::{Array, DocumentMut, Item, Table, TableLike, Value};

/// One change from the app.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Renderer(RendererMode),
    Gpu(GpuPreference),
    PauseBehindFullscreen(bool),
    SaveBattery(bool),
    FpsCap(u32),
    Mouse(MouseMode),
    KeyboardEnabled(bool),
    Tray(bool),
    /// Customize's "Apply to <screen>": show `look` on `screen`, and allow
    /// or refuse keys for its wallpaper. `None` leaves permissions untouched.
    Customize {
        screen: String,
        look: ScreenConfig,
        keyboard: Option<bool>,
        params: Vec<(Param, ParamValue)>,
    },
}

/// Applies `edit` to the config text `text`.
pub fn apply(text: &str, edit: &Edit) -> Result<String, String> {
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("config.toml: {e}"))?;
    let config = Config::parse(text)
        .map_err(|e| format!("config.toml: {e}"))?
        .config;
    let root = doc.as_table_mut();
    match edit {
        Edit::Renderer(mode) => {
            let mode = match mode {
                RendererMode::Auto => "auto",
                RendererMode::Gpu => "gpu",
                RendererMode::Cpu => "cpu",
            };
            set(root, "renderer", mode.into());
        }
        Edit::Gpu(gpu) => set(root, "gpu", gpu.to_string().into()),
        Edit::PauseBehindFullscreen(on) => set(
            table(root, "playback"),
            "pause_behind_fullscreen",
            (*on).into(),
        ),
        Edit::SaveBattery(on) => set(table(root, "playback"), "save_battery", (*on).into()),
        Edit::FpsCap(fps) => set(table(root, "playback"), "fps_cap", i64::from(*fps).into()),
        Edit::Mouse(mode) => set(table(root, "mouse"), "mode", mode.to_string().into()),
        Edit::KeyboardEnabled(on) => set(table(root, "keyboard"), "enabled", (*on).into()),
        Edit::Tray(on) => set(table(root, "system"), "tray", (*on).into()),
        Edit::Customize {
            screen,
            look,
            keyboard,
            params,
        } => {
            customize(root, &config, screen, look);
            for (p, value) in params {
                if value == &p.default_value() {
                    if let Some(t) = root
                        .get_mut("params")
                        .and_then(Item::as_table_like_mut)
                        .and_then(|t| t.get_mut(&look.wallpaper))
                        .and_then(Item::as_table_like_mut)
                    {
                        t.remove(&p.name);
                    }
                } else {
                    let v = p
                        .value_to_toml(value)
                        .ok_or_else(|| format!("invalid parameter {}", p.name))?;
                    let v = v.to_string().parse::<Value>().map_err(|e| e.to_string())?;
                    set(table(table(root, "params"), &look.wallpaper), &p.name, v);
                }
            }
            if let Some(on) = keyboard {
                allow_keys(root, &config, &look.wallpaper, *on);
            }
        }
    }
    Ok(doc.to_string())
}

/// Writes `look` as `[screens."<screen>"]`, keeping only what differs
/// from `[screens.default]`.
fn customize(root: &mut Table, config: &Config, screen: &str, look: &ScreenConfig) {
    let base = &config.default_screen;
    let screens = table(root, "screens");
    let target = table(screens, screen);
    match look.renderer {
        Some(mode) if look.renderer != base.renderer => {
            set(target, "renderer", mode.to_string().into())
        }
        _ => {
            target.remove("renderer");
        }
    }
    let color = |c: &ColorChoice| Value::from(c.to_string());
    let fit = |f: &Fit| Value::from(f.to_string());
    let entries: [(&str, bool, Value); 7] = [
        (
            "wallpaper",
            look.wallpaper == base.wallpaper,
            look.wallpaper.as_str().into(),
        ),
        ("fit", look.fit == base.fit, fit(&look.fit)),
        (
            "character_size",
            look.character_size == base.character_size,
            i64::from(look.character_size).into(),
        ),
        (
            "fps",
            look.fps == base.fps,
            look.fps.map_or(Value::from(0.0), |f| f64::from(f).into()),
        ),
        ("color", look.color == base.color, color(&look.color)),
        (
            "background",
            look.background == base.background,
            color(&look.background),
        ),
        (
            "effects",
            look.effects == base.effects,
            Value::Array(effects(look)),
        ),
    ];
    for (key, same, value) in entries {
        // A screen can't say "the wallpaper's own fps" over a default
        // that sets one; leaving `fps` out inherits the default's.
        if same || (key == "fps" && look.fps.is_none()) {
            target.remove(key);
        } else {
            set(target, key, value);
        }
    }
}

fn effects(look: &ScreenConfig) -> Array {
    let mut a = Array::new();
    for (on, name) in [
        (look.effects.glow, "glow"),
        (look.effects.ripple, "ripple"),
        (look.effects.lens, "lens"),
    ] {
        if on {
            a.push(name);
        }
    }
    a
}

fn allow_keys(root: &mut Table, config: &Config, spec: &str, allow: bool) {
    let listed = config.keyboard.allow.iter().any(|s| s == spec);
    if listed == allow {
        return;
    }
    let keyboard = table(root, "keyboard");
    let mut list = keyboard
        .get("allow")
        .and_then(Item::as_array)
        .cloned()
        .unwrap_or_default();
    if allow {
        list.push(spec);
    } else {
        list.retain(|v| v.as_str() != Some(spec));
    }
    set(keyboard, "allow", Value::Array(list));
}

fn table<'a>(parent: &'a mut dyn TableLike, key: &str) -> &'a mut dyn TableLike {
    let item = parent.entry(key).or_insert(Item::Table(Table::new()));
    if item.as_table_like().is_none() {
        *item = Item::Table(Table::new());
    }
    item.as_table_like_mut().expect("just made a table")
}

/// Sets `key`, keeping the old value's comments and spacing.
fn set(t: &mut dyn TableLike, key: &str, mut value: Value) {
    // Comments above a key belong to the key; replace only the value.
    if let Some(old) = t.get_mut(key).and_then(Item::as_value_mut) {
        *value.decor_mut() = old.decor().clone();
        *old = value;
        return;
    }
    t.insert(key, Item::Value(value));
}

#[cfg(test)]
mod tests {
    use super::*;
    use asciimural_core::{Effects, Rgb};

    fn parsed(text: &str) -> Config {
        Config::parse(text).unwrap().config
    }

    #[test]
    fn global_settings_keep_comments() {
        let text = apply(Config::STARTER, &Edit::FpsCap(144)).unwrap();
        assert!(text.contains("# No screen draws faster than this.\nfps_cap = 144"));
        let text = apply(&text, &Edit::Renderer(RendererMode::Cpu)).unwrap();
        let text = apply(&text, &Edit::Mouse(MouseMode::Off)).unwrap();
        let text = apply(&text, &Edit::Tray(false)).unwrap();
        let text = apply(&text, &Edit::KeyboardEnabled(true)).unwrap();
        let text = apply(&text, &Edit::SaveBattery(false)).unwrap();
        let text = apply(&text, &Edit::PauseBehindFullscreen(false)).unwrap();
        let c = parsed(&text);
        assert_eq!(c.playback.fps_cap, 144);
        assert_eq!(c.renderer, RendererMode::Cpu);
        assert_eq!(c.mouse, MouseMode::Off);
        assert!(!c.system.tray && c.keyboard.enabled);
        assert!(!c.playback.save_battery && !c.playback.pause_behind_fullscreen);
        assert_eq!(text.lines().count(), Config::STARTER.lines().count());
    }

    #[test]
    fn the_gpu_is_set_without_touching_the_renderer() {
        let named = GpuPreference::Named("Radeon \"Pro\" 5500M".into());
        // A file from before the setting existed, with tables and comments.
        let old = "# mine\nrenderer = \"cpu\" # quiet\n\n[playback]\nfps_cap = 30\n";
        for text in [Config::STARTER, old] {
            let before = parsed(text);
            let edited = apply(text, &Edit::Gpu(named.clone())).unwrap();
            let after = parsed(&edited);
            assert_eq!(after.gpu, named);
            assert_eq!(
                Config {
                    gpu: before.gpu.clone(),
                    ..after
                },
                before
            );
            let edited = apply(&edited, &Edit::Renderer(RendererMode::Gpu)).unwrap();
            assert_eq!(parsed(&edited).gpu, named);
        }
        let edited = apply(old, &Edit::Gpu(named)).unwrap();
        assert!(edited.starts_with("# mine\nrenderer = \"cpu\" # quiet\ngpu = "));
        assert!(
            edited.ends_with("\n\n[playback]\nfps_cap = 30\n"),
            "{edited}"
        );
    }

    #[test]
    fn customize_writes_only_the_differences() {
        let look = ScreenConfig {
            wallpaper: "moon".into(),
            character_size: 16,
            fps: Some(24.0),
            background: ColorChoice::Fixed(Rgb::new(0x0b, 0x0d, 0x14)),
            effects: Effects::NONE,
            ..ScreenConfig::default()
        };
        let edit = Edit::Customize {
            screen: "DP-1".into(),
            look: look.clone(),
            params: Vec::new(),
            keyboard: None,
        };
        let text = apply(Config::STARTER, &edit).unwrap();
        let c = parsed(&text);
        assert_eq!(c.screen("DP-1"), look);
        assert_eq!(c.screen("DP-2"), ScreenConfig::default());
        let (_, o) = &c.screens[0];
        assert_eq!(o.fit, None);
        assert_eq!(o.color, None);

        // Going back to the defaults empties the override.
        let edit = Edit::Customize {
            screen: "DP-1".into(),
            look: ScreenConfig::default(),
            params: Vec::new(),
            keyboard: None,
        };
        let c = parsed(&apply(&text, &edit).unwrap());
        assert_eq!(c.screens[0].1, Default::default());
    }

    #[test]
    fn customize_allows_and_refuses_keys() {
        let look = ScreenConfig {
            wallpaper: "~/art/planet.asc".into(),
            ..ScreenConfig::default()
        };
        let allow = |text: &str, on| {
            apply(
                text,
                &Edit::Customize {
                    screen: "DP-1".into(),
                    look: look.clone(),
                    keyboard: on,
                    params: Vec::new(),
                },
            )
            .unwrap()
        };
        let text = allow(Config::STARTER, Some(true));
        assert_eq!(parsed(&text).keyboard.allow, ["~/art/planet.asc"]);
        let text = allow(&text, None);
        assert_eq!(parsed(&text).keyboard.allow, ["~/art/planet.asc"]);
        let text = allow(&text, Some(true));
        assert_eq!(parsed(&text).keyboard.allow.len(), 1);
        let text = allow(&text, Some(false));
        assert!(parsed(&text).keyboard.allow.is_empty());
    }

    #[test]
    fn a_broken_file_is_not_edited() {
        assert!(apply("fps_cap = [", &Edit::FpsCap(30)).is_err());
        assert!(apply("[playback]\nfps_cap = 0\n", &Edit::FpsCap(30)).is_err());
    }
}
