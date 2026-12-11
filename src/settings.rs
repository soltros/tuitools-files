use std::{env, fs, io, path::PathBuf};

use crate::sort::ViewMode;

#[derive(Clone, Copy)]
pub(crate) struct Settings {
    pub default_view: ViewMode,
    pub show_icons: bool,
    pub show_info: bool,
    pub show_menu_bar: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            default_view: ViewMode::Icons,
            show_icons: true,
            show_info: false,
            show_menu_bar: false,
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
        settings
    }

    pub(crate) fn save(self) -> io::Result<()> {
        let path = path()?;
        let parent = path.parent().expect("settings path has parent");
        fs::create_dir_all(parent)?;
        let temporary = parent.join("tf_files.json.tmp");
        let contents = format!(
            "{{\n  \"default_view\": \"{}\",\n  \"show_icons\": {},\n  \"show_info\": {},\n  \"show_menu_bar\": {}\n}}\n",
            self.default_view.label(),
            self.show_icons,
            self.show_info,
            self.show_menu_bar
        );
        fs::write(&temporary, contents)?;
        fs::rename(temporary, path)
    }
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
