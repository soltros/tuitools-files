use std::{env, fs, io, path::PathBuf};

use crate::sort::ViewMode;

#[derive(Clone)]
pub(crate) struct Settings {
    pub default_view: ViewMode,
    pub show_icons: bool,
    pub show_info: bool,
    pub show_menu_bar: bool,
    pub icon_zoom: u8,
    pub disabled_plugins: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            default_view: ViewMode::Details,
            show_icons: true,
            show_info: false,
            show_menu_bar: true,
            icon_zoom: 100,
            disabled_plugins: Vec::new(),
        }
    }
}

impl Settings {
    pub(crate) fn load() -> Self {
        let Ok(path) = path() else {
            return Self::default();
        };
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut settings = Self::default();
        if let Some(value) = string_value(&text, "default_view") {
            settings.default_view = match value.as_str() {
                "Details" => ViewMode::Details,
                "Compact" => ViewMode::Compact,
                "Plain" => ViewMode::Plain,
                "Columns" => ViewMode::Columns,
                "List" => ViewMode::List,
                "Gallery" => ViewMode::Gallery,
                _ => ViewMode::Icons,
            };
        }
        if let Some(value) = bool_value(&text, "show_icons") {
            settings.show_icons = value;
        }
        if let Some(value) = bool_value(&text, "show_info") {
            settings.show_info = value;
        }
        if let Some(value) = bool_value(&text, "show_menu_bar") {
            settings.show_menu_bar = value;
        }
        if let Some(value) = number_value(&text, "icon_zoom") {
            settings.icon_zoom = value.clamp(50, 200) as u8;
        }
        settings.disabled_plugins = string_array_value(&text, "disabled_plugins");
        settings
    }

    pub(crate) fn save(&self) -> io::Result<()> {
        let path = path()?;
        let parent = path.parent().expect("settings path has parent");
        fs::create_dir_all(parent)?;
        let temporary = parent.join("tf_files.json.tmp");
        let disabled_plugins = self
            .disabled_plugins
            .iter()
            .map(|plugin| format!("\"{plugin}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let contents = format!(
            "{{\n  \"default_view\": \"{}\",\n  \"show_icons\": {},\n  \"show_info\": {},\n  \"show_menu_bar\": {},\n  \"icon_zoom\": {},\n  \"disabled_plugins\": [{}]\n}}\n",
            self.default_view.label(),
            self.show_icons,
            self.show_info,
            self.show_menu_bar,
            self.icon_zoom,
            disabled_plugins
        );
        fs::write(&temporary, contents)?;
        fs::rename(temporary, path)
    }
}

fn number_value(text: &str, key: &str) -> Option<u64> {
    let rest = text.split_once(&format!("\"{key}\""))?.1;
    rest.split_once(':')?
        .1
        .trim_start()
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

fn path() -> io::Result<PathBuf> {
    env::home_dir()
        .map(|home| home.join(".config/tuitools/tf_files.json"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No home directory"))
}

fn string_value(text: &str, key: &str) -> Option<String> {
    let rest = text.split_once(&format!("\"{key}\""))?.1;
    let value = rest.split_once(':')?.1.trim_start();
    let value = value.strip_prefix('"')?;
    Some(value.split_once('"')?.0.to_owned())
}

fn bool_value(text: &str, key: &str) -> Option<bool> {
    let rest = text.split_once(&format!("\"{key}\""))?.1;
    let value = rest.split_once(':')?.1.trim_start();
    if value.starts_with("true") {
        Some(true)
    } else if value.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn string_array_value(text: &str, key: &str) -> Vec<String> {
    let Some(rest) = text.split_once(&format!("\"{key}\"")).map(|(_, rest)| rest) else {
        return Vec::new();
    };
    let Some((_, value)) = rest.split_once('[') else {
        return Vec::new();
    };
    let Some((value, _)) = value.split_once(']') else {
        return Vec::new();
    };
    value
        .split(',')
        .filter_map(|item| item.trim().strip_prefix('"')?.strip_suffix('"'))
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}
