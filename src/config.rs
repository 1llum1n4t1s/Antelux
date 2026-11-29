//! 設定ファイル（TOML）。指定できるのはフォルダーのパスと削除の範囲だけ。

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// 中身だけ消す（対象フォルダーは残す）。
    #[default]
    Contents,
    /// フォルダーごと消す。
    Whole,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Contents => "contents",
            Mode::Whole => "whole",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub path: PathBuf,
    #[serde(default)]
    pub mode: Mode,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub target: Vec<Target>,
}

/// 設定の文字列を解釈する。target が0件ならエラー。
pub fn parse(text: &str) -> Result<Config, String> {
    let cfg: Config = toml::from_str(text).map_err(|e| e.to_string())?;
    if cfg.target.is_empty() {
        return Err("[[target]] が1件もありません".to_string());
    }
    Ok(cfg)
}

pub fn load(path: &Path) -> Result<Config, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("設定を読めません: {}: {e}", path.display()))?;
    parse(&text).map_err(|e| format!("設定が不正です: {}: {e}", path.display()))
}
