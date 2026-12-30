//! Settings: the defaults below, each of which an `ABS_BAR_<NAME>` environment variable overrides.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

/// Edit these to change what the binary does with no environment variables set.
mod defaults {
    use super::{Exclusivity, Layer, VAnchor};

    /// Used to set layer rules in the Hyprland config.
    pub const NAMESPACE: &str = "statusbar";

    /// Vertical anchor: `Top` or `Bottom`.
    pub const VANCHOR: VAnchor = VAnchor::Bottom;
    /// Layer: `Background`, `Bottom`, `Top` or `Overlay`.
    pub const LAYER: Layer = Layer::Bottom;
    /// Exclusivity of the center window. `Exclusive` tells Hyprland to reserve space for the bar.
    pub const EXCLUSIVITY: Exclusivity = Exclusivity::Normal;

    /// IDs of the monitors to show the bar on (see `hyprctl monitors`).
    pub const MONITORS: &[i32] = &[1];
    /// Ignores `MONITORS` and shows the bar on each monitor.
    pub const IS_ON_EACH_MONITOR: bool = true;

    /// Folder with your own `style.css` and `icons`, applied over the built-in ones.
    pub const ASSETS: Option<&str> = None;

    /// Width of each visualizer bar.
    pub const CAVA_WIDTH: i32 = 3;
    /// Max height of each visualizer bar, better not above 32.
    pub const CAVA_MAX_HEIGHT: i32 = 32;

    /// First and last workspace on each monitor. Others show the workspaces that exist.
    pub const WORKSPACES_RANGE_PER_MONITOR: &[(&str, (i32, i32))] =
        &[("HDMI-A-4", (1, 9)), ("DP-3", (10, 10))];
    /// Ignores the ranges and shows only existing workspaces.
    pub const IS_WORKSPACES_DYNAMIC: bool = false;
    /// Raises the workspaces above windows for a moment when the workspace changes.
    pub const SHOW_WORKSPACES_WHEN_CHANGING: bool = true;

    /// Bash command run by the menu button.
    pub const MENU_COMMAND: &str = "vicinae toggle";
    /// Bash command run by the notifications button.
    pub const NOTIFICATIONS_COMMAND: &str = "swaync-client -t";
}

pub const ENV_PREFIX: &str = "ABS_BAR_";

macro_rules! keyword_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $word:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($variant),+ }

        impl FromStr for $name {
            type Err = String;
            fn from_str(s: &str) -> Result<Self, String> {
                match s.to_ascii_uppercase().as_str() {
                    $($word => Ok(Self::$variant),)+
                    _ => Err(format!("expected one of: {}", [$($word),+].join(", "))),
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(match self { $(Self::$variant => $word),+ })
            }
        }
    };
}

keyword_enum!(VAnchor { Top = "TOP", Bottom = "BOTTOM" });
keyword_enum!(Layer { Background = "BACKGROUND", Bottom = "BOTTOM", Top = "TOP", Overlay = "OVERLAY" });
keyword_enum!(Exclusivity { Normal = "NORMAL", Exclusive = "EXCLUSIVE", Ignore = "IGNORE" });

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub namespace: String,
    pub vanchor: VAnchor,
    pub layer: Layer,
    pub exclusivity: Exclusivity,
    pub monitors: Vec<i32>,
    pub is_on_each_monitor: bool,
    pub assets: Option<PathBuf>,
    pub cava_width: i32,
    pub cava_max_height: i32,
    pub workspaces_range_per_monitor: BTreeMap<String, (i32, i32)>,
    pub is_workspaces_dynamic: bool,
    pub show_workspaces_when_changing: bool,
    pub menu_command: String,
    pub notifications_command: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            namespace: defaults::NAMESPACE.into(),
            vanchor: defaults::VANCHOR,
            layer: defaults::LAYER,
            exclusivity: defaults::EXCLUSIVITY,
            monitors: defaults::MONITORS.to_vec(),
            is_on_each_monitor: defaults::IS_ON_EACH_MONITOR,
            assets: defaults::ASSETS.map(expand_home),
            cava_width: defaults::CAVA_WIDTH,
            cava_max_height: defaults::CAVA_MAX_HEIGHT,
            workspaces_range_per_monitor: defaults::WORKSPACES_RANGE_PER_MONITOR
                .iter()
                .map(|(name, range)| (name.to_string(), *range))
                .collect(),
            is_workspaces_dynamic: defaults::IS_WORKSPACES_DYNAMIC,
            show_workspaces_when_changing: defaults::SHOW_WORKSPACES_WHEN_CHANGING,
            menu_command: defaults::MENU_COMMAND.into(),
            notifications_command: defaults::NOTIFICATIONS_COMMAND.into(),
        }
    }
}

impl Config {
    /// Reads the environment. A value that makes no sense is reported and ignored.
    pub fn from_env() -> Self {
        let (config, problems) = Self::from_lookup(|name| std::env::var(name).ok());
        for problem in problems {
            eprintln!("abs-bar: {problem}");
        }
        config
    }

    /// Like [`Config::from_env`] with any source of variables; returns the problems found too.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> (Self, Vec<String>) {
        let mut config = Self::default();
        let mut problems = vec![];
        let mut apply = |name: &str, set: &mut dyn FnMut(&str) -> Result<(), String>| {
            let name = format!("{ENV_PREFIX}{name}");
            if let Some(value) = lookup(&name).filter(|v| !v.trim().is_empty())
                && let Err(why) = set(value.trim())
            {
                problems.push(format!("ignoring {name}={value:?}: {why}"));
            }
        };

        apply("NAMESPACE", &mut |v| store(&mut config.namespace, Ok(v.into())));
        apply("VANCHOR", &mut |v| store(&mut config.vanchor, v.parse()));
        apply("LAYER", &mut |v| store(&mut config.layer, v.parse()));
        apply("EXCLUSIVITY", &mut |v| store(&mut config.exclusivity, v.parse()));
        apply("MONITORS", &mut |v| store(&mut config.monitors, parse_list(v)));
        apply("IS_ON_EACH_MONITOR", &mut |v| store(&mut config.is_on_each_monitor, parse_bool(v)));
        apply("ASSETS", &mut |v| store(&mut config.assets, Ok(Some(expand_home(v)))));
        apply("CAVA_WIDTH", &mut |v| store(&mut config.cava_width, parse_size(v)));
        apply("CAVA_MAX_HEIGHT", &mut |v| store(&mut config.cava_max_height, parse_size(v)));
        apply("WORKSPACES_RANGE_PER_MONITOR", &mut |v| {
            store(&mut config.workspaces_range_per_monitor, parse_ranges(v))
        });
        apply("IS_WORKSPACES_DYNAMIC", &mut |v| {
            store(&mut config.is_workspaces_dynamic, parse_bool(v))
        });
        apply("SHOW_WORKSPACES_WHEN_CHANGING", &mut |v| {
            store(&mut config.show_workspaces_when_changing, parse_bool(v))
        });
        apply("MENU_COMMAND", &mut |v| store(&mut config.menu_command, Ok(v.into())));
        apply("NOTIFICATIONS_COMMAND", &mut |v| {
            store(&mut config.notifications_command, Ok(v.into()))
        });
        (config, problems)
    }

    /// Text for `--help`: every variable with its built-in default.
    pub fn help() -> String {
        let d = Self::default();
        let list = |items: &[i32]| items.iter().map(i32::to_string).collect::<Vec<_>>().join(",");
        let ranges = d
            .workspaces_range_per_monitor
            .iter()
            .map(|(name, (first, last))| format!("{name}={first}-{last}"))
            .collect::<Vec<_>>()
            .join(",");
        let rows: [(&str, String, &str); 14] = [
            ("NAMESPACE", d.namespace, "layer namespace"),
            ("VANCHOR", d.vanchor.to_string(), "TOP or BOTTOM"),
            ("LAYER", d.layer.to_string(), "BACKGROUND, BOTTOM, TOP or OVERLAY"),
            ("EXCLUSIVITY", d.exclusivity.to_string(), "NORMAL, EXCLUSIVE or IGNORE"),
            ("MONITORS", list(&d.monitors), "monitor IDs from hyprctl monitors"),
            ("IS_ON_EACH_MONITOR", d.is_on_each_monitor.to_string(), "ignore MONITORS"),
            (
                "ASSETS",
                d.assets.map(|p| p.display().to_string()).unwrap_or("built-in".into()),
                "folder with your own style.css and icons",
            ),
            ("CAVA_WIDTH", d.cava_width.to_string(), "visualizer bar width"),
            ("CAVA_MAX_HEIGHT", d.cava_max_height.to_string(), "visualizer bar max height"),
            ("WORKSPACES_RANGE_PER_MONITOR", ranges, "first and last workspace per monitor"),
            (
                "IS_WORKSPACES_DYNAMIC",
                d.is_workspaces_dynamic.to_string(),
                "only existing workspaces",
            ),
            (
                "SHOW_WORKSPACES_WHEN_CHANGING",
                d.show_workspaces_when_changing.to_string(),
                "raise the workspaces on change",
            ),
            ("MENU_COMMAND", d.menu_command, "menu button"),
            ("NOTIFICATIONS_COMMAND", d.notifications_command, "notifications button"),
        ];
        let mut text = String::from("Status bar for Hyprland\n\nEnvironment variables:\n");
        for (name, default, about) in rows {
            text += &format!("  {ENV_PREFIX}{name}\n      {about} [default: {default}]\n");
        }
        text
    }
}

fn store<T>(slot: &mut T, value: Result<T, String>) -> Result<(), String> {
    *slot = value?;
    Ok(())
}

fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            gtk::glib::home_dir().join(rest.trim_start_matches('/'))
        }
        _ => path.into(),
    }
}

fn parse_bool(s: &str) -> Result<bool, String> {
    match s.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err("expected true or false".into()),
    }
}

fn parse_size(s: &str) -> Result<i32, String> {
    s.parse()
        .ok()
        .filter(|n| (1..=1000).contains(n))
        .ok_or("expected a number from 1 to 1000".into())
}

fn parse_list(s: &str) -> Result<Vec<i32>, String> {
    s.split(',').map(|n| n.trim().parse().map_err(|_| "expected numbers like 0,1".into())).collect()
}

/// `HDMI-A-4=1-9,DP-3=10`
fn parse_ranges(s: &str) -> Result<BTreeMap<String, (i32, i32)>, String> {
    s.split(',')
        .map(|entry| {
            let (name, range) = entry.split_once('=')?;
            let (first, last) = range.split_once('-').unwrap_or((range, range));
            let (first, last) = (first.trim().parse().ok()?, last.trim().parse().ok()?);
            let name = name.trim();
            // The upper bound keeps a typo from creating thousands of buttons.
            let sane = !name.is_empty() && first >= 1 && first <= last && last - first < 100;
            sane.then(|| (name.to_string(), (first, last)))
        })
        .collect::<Option<_>>()
        .ok_or("expected ranges like HDMI-A-4=1-9,DP-3=10".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(vars: &[(&str, &str)]) -> (Config, Vec<String>) {
        Config::from_lookup(|name| {
            vars.iter()
                .find(|(n, _)| format!("{ENV_PREFIX}{n}") == name)
                .map(|(_, v)| v.to_string())
        })
    }

    #[test]
    fn no_variables_means_defaults() {
        assert_eq!(with(&[]), (Config::default(), vec![]));
        assert_eq!(with(&[("LAYER", ""), ("MENU_COMMAND", " ")]), (Config::default(), vec![]));
    }

    #[test]
    fn every_variable_overrides_its_default() {
        let (config, problems) = with(&[
            ("NAMESPACE", "test"),
            ("VANCHOR", "top"),
            ("LAYER", "OVERLAY"),
            ("EXCLUSIVITY", "exclusive"),
            ("MONITORS", "0, 2"),
            ("IS_ON_EACH_MONITOR", "false"),
            ("ASSETS", "/tmp/assets"),
            ("CAVA_WIDTH", "4"),
            ("CAVA_MAX_HEIGHT", "20"),
            ("WORKSPACES_RANGE_PER_MONITOR", "eDP-1=1-5, DP-1=6"),
            ("IS_WORKSPACES_DYNAMIC", "yes"),
            ("SHOW_WORKSPACES_WHEN_CHANGING", "0"),
            ("MENU_COMMAND", "wofi --show drun"),
            ("NOTIFICATIONS_COMMAND", "true"),
        ]);
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(
            config,
            Config {
                namespace: "test".into(),
                vanchor: VAnchor::Top,
                layer: Layer::Overlay,
                exclusivity: Exclusivity::Exclusive,
                monitors: vec![0, 2],
                is_on_each_monitor: false,
                assets: Some("/tmp/assets".into()),
                cava_width: 4,
                cava_max_height: 20,
                workspaces_range_per_monitor: BTreeMap::from([
                    ("eDP-1".into(), (1, 5)),
                    ("DP-1".into(), (6, 6)),
                ]),
                is_workspaces_dynamic: true,
                show_workspaces_when_changing: false,
                menu_command: "wofi --show drun".into(),
                notifications_command: "true".into(),
            }
        );
    }

    #[test]
    fn bad_values_are_reported_and_keep_the_default() {
        let bad = [
            ("VANCHOR", "left"),
            ("LAYER", "1"),
            ("MONITORS", "a"),
            ("IS_ON_EACH_MONITOR", "maybe"),
            ("CAVA_WIDTH", "-1"),
            ("CAVA_MAX_HEIGHT", "0"),
            ("WORKSPACES_RANGE_PER_MONITOR", "DP-1=9-1"),
        ];
        let (config, problems) = with(&bad);
        assert_eq!(config, Config::default());
        assert_eq!(problems.len(), bad.len());
        assert!(
            problems[0].contains("ABS_BAR_VANCHOR=\"left\"") && problems[0].contains("TOP, BOTTOM")
        );
    }

    #[test]
    fn home_is_expanded() {
        let (config, _) = with(&[("ASSETS", "~/bar")]);
        assert_eq!(config.assets, Some(gtk::glib::home_dir().join("bar")));
    }

    #[test]
    fn help_lists_every_variable() {
        let help = Config::help();
        assert_eq!(help.matches(ENV_PREFIX).count(), 14);
        assert!(help.contains("HDMI-A-4=1-9"));
    }
}
