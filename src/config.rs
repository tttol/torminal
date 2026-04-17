use serde::Deserialize;
use std::fs;

#[derive(Deserialize, Clone)]
pub struct FontConfig {
    pub primary: String,
    pub fallback: Vec<String>,
    pub size: f32,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            primary: "monospace".to_string(),
            fallback: vec!["Hiragino Kaku Gothic ProN".to_string()],
            size: 14.0,
        }
    }
}

#[derive(Deserialize, Clone)]
pub struct ColorsConfig {
    pub background: String,
    pub foreground: String,
}

impl Default for ColorsConfig {
    fn default() -> Self {
        Self {
            background: "#1e1e2e".to_string(),
            foreground: "#cdd6f4".to_string(),
        }
    }
}

#[derive(Deserialize, Clone, Default)]
pub struct Config {
    #[serde(default)]
    pub font: FontConfig,
    #[serde(default)]
    pub colors: ColorsConfig,
}

impl Config {
    pub fn load() -> Self {
        let path = dirs_path();
        fs::read_to_string(path)
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn bg_color(&self) -> wgpu::Color {
        parse_hex_color(&self.colors.background).unwrap_or(wgpu::Color { r: 0.118, g: 0.118, b: 0.180, a: 1.0 })
    }
}

fn dirs_path() -> std::path::PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    std::path::PathBuf::from(home).join(".config/torminal/config.toml")
}

fn parse_hex_color(s: &str) -> Option<wgpu::Color> {
    let s = s.trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()? as f64 / 255.0;
    let g = u8::from_str_radix(&s[2..4], 16).ok()? as f64 / 255.0;
    let b = u8::from_str_radix(&s[4..6], 16).ok()? as f64 / 255.0;
    Some(wgpu::Color { r, g, b, a: 1.0 })
}
