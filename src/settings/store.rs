//! 设置的读写（JSON，原子替换，损坏时保留备份并回退默认值）。

use std::path::PathBuf;

use super::model::AppSettings;

pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// 读取设置；文件不存在或损坏时返回默认值，不阻断启动
    pub fn load(&self) -> AppSettings {
        match std::fs::read(&self.path) {
            Ok(bytes) => {
                if bytes.is_empty() {
                    return AppSettings::default();
                }
                match serde_json::from_slice::<AppSettings>(&bytes) {
                    Ok(mut settings) => {
                        settings.sanitize();
                        settings
                    }
                    Err(e) => {
                        crate::util::log_warn("settings", &format!("设置文件解析失败，使用默认值：{}", e));
                        // 保留损坏文件用于诊断，同时避免反复失败
                        let backup = self.path.with_extension("json.bad");
                        let _ = std::fs::rename(&self.path, &backup);
                        AppSettings::default()
                    }
                }
            }
            Err(_) => AppSettings::default(),
        }
    }

    pub fn save(&self, settings: &AppSettings) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
        crate::util::write_file_atomic(&self.path, &json)
            .map_err(|e| format!("保存设置失败：{}", e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_in_temp_dir() {
        let dir = std::env::temp_dir().join("hovertranslate_test_settings");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("settings.json");
        let store = SettingsStore::new(path.clone());
        let mut s = AppSettings::default();
        s.hover_delay_ms = 400;
        store.save(&s).unwrap();
        let loaded = store.load();
        assert_eq!(loaded.hover_delay_ms, 400);
        let _ = std::fs::remove_file(&path);
    }
}
