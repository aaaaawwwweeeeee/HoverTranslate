//! 有界本地缓存：内存索引 + JSON 快照 + 音频文件。
//!
//! 首版刻意不使用 SQLite：
//! - 内存字典 + JSON 快照即可满足单词级缓存规模；
//! - 严格保持单文件绿色分发；
//! - 缓存损坏不影响设置与密钥。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::model::TranslationResult;
use crate::util::{log_warn, now_unix, write_file_atomic};

const CACHE_VERSION: u32 = 1;
const MAX_ENTRIES: usize = 20_000;
const MAX_AUDIO_FILES: usize = 4_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheEntry {
    pub last_used: i64,
    pub result: TranslationResult,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct CacheSnapshot {
    version: u32,
    entries: HashMap<String, CacheEntry>,
    audio: HashMap<String, i64>,
}

#[derive(Default)]
struct Inner {
    entries: HashMap<String, CacheEntry>,
    audio: HashMap<String, i64>,
    dirty: bool,
}

pub struct CacheStore {
    translation_path: PathBuf,
    audio_dir: PathBuf,
    inner: Mutex<Inner>,
    enabled: AtomicBool,
    limit_bytes: AtomicU64,
}

pub struct CacheStats {
    pub translation_entries: usize,
    pub audio_files: usize,
    pub audio_bytes: u64,
    pub translation_bytes: u64,
}

impl CacheStore {
    pub fn new(translation_path: PathBuf, audio_dir: PathBuf, enabled: bool, limit_bytes: u64) -> Self {
        Self {
            translation_path,
            audio_dir,
            inner: Mutex::new(Inner::default()),
            enabled: AtomicBool::new(enabled),
            limit_bytes: AtomicU64::new(limit_bytes),
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    pub fn set_limit_bytes(&self, limit: u64) {
        self.limit_bytes.store(limit, Ordering::Release);
    }


    /// 从 JSON 快照加载索引；损坏时重建
    pub fn load(&self) {
        let bytes = match std::fs::read(&self.translation_path) {
            Ok(b) => b,
            Err(_) => return,
        };
        if bytes.is_empty() {
            return;
        }
        match serde_json::from_slice::<CacheSnapshot>(&bytes) {
            Ok(snapshot) if snapshot.version == CACHE_VERSION => {
                if let Ok(mut inner) = self.inner.lock() {
                    inner.entries = snapshot.entries;
                    inner.audio = snapshot.audio;
                    inner.dirty = false;
                }
            }
            _ => {
                log_warn("cache", "翻译缓存损坏，已备份并重建索引");
                let backup = self.translation_path.with_extension("json.bad");
                let _ = std::fs::rename(&self.translation_path, &backup);
            }
        }
    }

    pub fn get_translation(&self, key: &str) -> Option<TranslationResult> {
        let mut inner = self.inner.lock().ok()?;
        let result = {
            let entry = inner.entries.get_mut(key)?;
            entry.last_used = now_unix();
            entry.result.clone()
        };
        inner.dirty = true;
        Some(result)
    }

    pub fn put_translation(&self, key: String, result: TranslationResult) {
        if !self.enabled() {
            return;
        }
        if let Ok(mut inner) = self.inner.lock() {
            if inner.entries.len() >= MAX_ENTRIES && !inner.entries.contains_key(&key) {
                // 淘汰最久未使用的一半条目
                let mut items: Vec<(String, i64)> = inner
                    .entries
                    .iter()
                    .map(|(k, v)| (k.clone(), v.last_used))
                    .collect();
                items.sort_by_key(|(_, t)| *t);
                for (k, _) in items.into_iter().take(MAX_ENTRIES / 4) {
                    inner.entries.remove(&k);
                }
            }
            inner.entries.insert(
                key,
                CacheEntry {
                    last_used: now_unix(),
                    result,
                },
            );
            inner.dirty = true;
        }
    }

    /// 查找已缓存的音频文件（先 mp3 再 wav）
    pub fn find_audio(&self, key: &str) -> Option<PathBuf> {
        for ext in ["mp3", "wav", "m4a"] {
            let path = self.audio_dir.join(format!("{}.{}", key, ext));
            if path.is_file() {
                self.touch_audio(&path);
                return Some(path);
            }
        }
        None
    }


    fn touch_audio(&self, path: &Path) {
        if !self.enabled() {
            return;
        }
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if let Ok(mut inner) = self.inner.lock() {
                inner.audio.insert(name.to_string(), now_unix());
                inner.dirty = true;
            }
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.inner.lock().map(|i| i.dirty).unwrap_or(false)
    }

    /// 序列化快照（原子替换）
    pub fn save(&self) {
        let (snapshot, dirty) = {
            let mut inner = match self.inner.lock() {
                Ok(i) => i,
                Err(_) => return,
            };
            let snapshot = CacheSnapshot {
                version: CACHE_VERSION,
                entries: inner.entries.clone(),
                audio: inner.audio.clone(),
            };
            let dirty = inner.dirty;
            inner.dirty = false;
            (snapshot, dirty)
        };
        if !dirty {
            return;
        }
        match serde_json::to_vec(&snapshot) {
            Ok(bytes) => {
                if let Err(e) = write_file_atomic(&self.translation_path, &bytes) {
                    log_warn("cache", &format!("写入翻译缓存失败：{}", e));
                }
            }
            Err(e) => log_warn("cache", &format!("序列化缓存失败：{}", e)),
        }
    }

    /// 音频总占用（字节）
    pub fn audio_bytes(&self) -> u64 {
        let mut total = 0u64;
        if let Ok(rd) = std::fs::read_dir(&self.audio_dir) {
            for entry in rd.flatten() {
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        total += meta.len();
                    }
                }
            }
        }
        total
    }

    pub fn stats(&self) -> CacheStats {
        let (entries, audio_files) = {
            let inner = self.inner.lock().ok();
            match inner {
                Some(i) => (i.entries.len(), i.audio.len()),
                None => (0, 0),
            }
        };
        let audio_bytes = self.audio_bytes();
        let translation_bytes = std::fs::metadata(&self.translation_path)
            .map(|m| m.len())
            .unwrap_or(0);
        CacheStats {
            translation_entries: entries,
            audio_files,
            audio_bytes,
            translation_bytes,
        }
    }

    /// 超出容量时优先删除最久未使用的音频
    pub fn enforce_limit(&self) {
        let limit = self.limit_bytes.load(Ordering::Acquire);
        if limit == 0 {
            return;
        }

        let mut files: Vec<(PathBuf, u64, i64)> = Vec::new();
        let mut total = 0u64;
        if let Ok(rd) = std::fs::read_dir(&self.audio_dir) {
            for entry in rd.flatten() {
                let path = entry.path();
                let meta = match entry.metadata() {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                if !meta.is_file() {
                    continue;
                }
                total += meta.len();
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                let last_used = self
                    .inner
                    .lock()
                    .ok()
                    .and_then(|i| i.audio.get(name).copied())
                    .unwrap_or_else(|| {
                        meta.modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs() as i64)
                            .unwrap_or(0)
                    });
                files.push((path, meta.len(), last_used));
            }
        }

        if total <= limit && files.len() <= MAX_AUDIO_FILES {
            return;
        }

        files.sort_by_key(|(_, _, t)| *t);
        let file_count = files.len();
        let mut removed = 0usize;
        for (path, size, _) in files {
            // 字节未超限且文件数未超限时停止；
            // 旧逻辑在字节未超限时直接跳出，文件数上限（4000 个）永远不会生效
            if total <= limit && file_count - removed <= MAX_AUDIO_FILES {
                break;
            }
            match std::fs::remove_file(&path) {
                Ok(()) => {
                    total = total.saturating_sub(size);
                    removed += 1;
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if let Ok(mut inner) = self.inner.lock() {
                            inner.audio.remove(name);
                            inner.dirty = true;
                        }
                    }
                }
                // 删除失败必须留痕：静默失败会让"缓存上限"看起来完全无效
                Err(e) => {
                    log_warn(
                        "cache",
                        &format!("清理音频文件失败：{}（{}）", path.display(), e),
                    );
                }
            }
        }
        if removed > 0 {
            crate::util::log_info("cache", &format!("清理音频缓存 {} 个文件", removed));
        }
    }

    pub fn clear_translations(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.entries.clear();
            inner.dirty = true;
        }
        let _ = std::fs::remove_file(&self.translation_path);
    }

    pub fn clear_audio(&self) {
        if let Ok(rd) = std::fs::read_dir(&self.audio_dir) {
            for entry in rd.flatten() {
                let path = entry.path();
                if path.is_file() {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        if let Ok(mut inner) = self.inner.lock() {
            inner.audio.clear();
            inner.dirty = true;
        }
    }

    pub fn clear_all(&self) {
        self.clear_translations();
        self.clear_audio();
        let _ = std::fs::remove_file(&self.translation_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(tag: &str) -> CacheStore {
        let dir = std::env::temp_dir().join(format!("ht_cache_test_{}", tag));
        let _ = std::fs::create_dir_all(dir.join("audio"));
        CacheStore::new(
            dir.join("cache.json"),
            dir.join("audio"),
            true,
            1024 * 1024,
        )
    }

    #[test]
    fn put_get_and_persist() {
        let store = temp_store("persist");
        store.clear_all();
        let result = TranslationResult {
            source_text: "hello".into(),
            translated_text: "你好".into(),
            provider: "test".into(),
            ..Default::default()
        };
        store.put_translation("k1".into(), result);
        assert!(store.get_translation("k1").is_some());
        store.save();

        let store2 = temp_store("persist");
        store2.load();
        assert_eq!(
            store2.get_translation("k1").map(|r| r.translated_text),
            Some("你好".to_string())
        );
        store.clear_all();
    }

    #[test]
    fn privacy_mode_does_not_write() {
        let store = temp_store("privacy");
        store.clear_all();
        store.set_enabled(false);
        store.put_translation(
            "k2".into(),
            TranslationResult {
                source_text: "x".into(),
                ..Default::default()
            },
        );
        assert!(store.get_translation("k2").is_none());
        store.clear_all();
    }

    /// 隐私模式端到端：写入不落盘，重启（重新 load）后也读不到
    #[test]
    fn privacy_mode_no_persistence_across_restart() {
        let dir = std::env::temp_dir().join("ht_cache_test_privacy_e2e");
        let path = dir.join("cache.json");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::remove_file(&path);

        let store = CacheStore::new(path.clone(), dir.join("audio"), false, 1024 * 1024);
        store.put_translation(
            "secret".into(),
            TranslationResult {
                source_text: "hello".into(),
                translated_text: "你好".into(),
                ..Default::default()
            },
        );
        store.save();

        // 快照文件根本不应被写出（没有任何脏数据）
        assert!(!path.exists(), "隐私模式下不应写入缓存快照");

        // 模拟重启：新实例从磁盘加载
        let store2 = CacheStore::new(path.clone(), dir.join("audio"), false, 1024 * 1024);
        store2.load();
        assert!(store2.get_translation("secret").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 隐私模式下发音文件仍会被临时下载（播放后即删），但不会进入缓存索引
    #[test]
    fn privacy_mode_audio_not_indexed() {
        let dir = std::env::temp_dir().join("ht_cache_test_privacy_audio");
        let audio_dir = dir.join("audio");
        let _ = std::fs::create_dir_all(&audio_dir);
        let file = audio_dir.join("abc.mp3");
        std::fs::write(&file, b"fake-audio-data-for-test").unwrap();

        let store = CacheStore::new(dir.join("cache.json"), audio_dir.clone(), false, 1024 * 1024);
        // 文件存在，查找成功（否则无法发音）
        assert!(store.find_audio("abc").is_some());

        store.save();
        // 索引未记录该文件：重新加载后 audio 表为空
        let store2 = CacheStore::new(dir.join("cache.json"), audio_dir.clone(), false, 1024 * 1024);
        store2.load();
        assert_eq!(store2.stats().audio_files, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 缓存达到上限：按最久未使用清理音频，直到回到上限内
    #[test]
    fn enforce_limit_removes_oldest_audio() {
        use std::time::{Duration, SystemTime};

        let dir = std::env::temp_dir().join("ht_cache_test_limit");
        let audio_dir = dir.join("audio");
        // 清掉上次运行残留，保证文件修改时间可控
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&audio_dir);

        // 三个 600 字节的文件，修改时间错开；上限 1500 字节只能容纳两个
        let write_with_age = |name: &str, age_secs: u64| {
            let path = audio_dir.join(name);
            std::fs::write(&path, vec![b'a'; 600]).unwrap();
            let f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            let mtime = SystemTime::now() - Duration::from_secs(age_secs);
            f.set_modified(mtime).unwrap();
        };
        write_with_age("oldest.bin", 100);
        write_with_age("middle.bin", 50);
        write_with_age("newest.bin", 0);

        // 注意：本测试需要测试进程具备文件删除权限。
        // 工作区会给 EXE 继承 Low 完整性标签，Low 进程删除文件会被拒绝，
        // 导致本测试在该环境下失败；对测试二进制执行
        // `icacls <test-exe> /setintegritylevel M` 后即可通过（交付 EXE 同理）。
        let store = CacheStore::new(dir.join("cache.json"), audio_dir.clone(), true, 1500);
        store.enforce_limit();

        assert!(!audio_dir.join("oldest.bin").exists(), "最旧的应被清理");
        assert!(audio_dir.join("middle.bin").exists());
        assert!(audio_dir.join("newest.bin").exists());
        assert!(store.audio_bytes() <= 1500);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 未达上限时不清理任何文件
    #[test]
    fn enforce_limit_noop_under_limit() {
        let dir = std::env::temp_dir().join("ht_cache_test_limit_noop");
        let audio_dir = dir.join("audio");
        let _ = std::fs::create_dir_all(&audio_dir);
        std::fs::write(audio_dir.join("a.bin"), vec![b'a'; 100]).unwrap();

        let store = CacheStore::new(dir.join("cache.json"), audio_dir.clone(), true, 1024 * 1024);
        store.enforce_limit();
        assert!(audio_dir.join("a.bin").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 翻译条目数到达上限（2 万条）时，淘汰最久未使用的四分之一，保证还能继续写入
    #[test]
    fn translation_entries_evicted_at_cap() {
        let store = temp_store("cap");
        store.clear_all();
        let result = TranslationResult {
            source_text: "x".into(),
            ..Default::default()
        };
        for i in 0..20_000 {
            store.put_translation(format!("k{:05}", i), result.clone());
        }
        assert_eq!(store.stats().translation_entries, 20_000);
        // 再写一条触发淘汰
        store.put_translation("fresh".into(), result.clone());
        let entries = store.stats().translation_entries;
        assert!(
            entries <= 20_000 - 20_000 / 4 + 1,
            "触发淘汰后应显著少于上限：{}",
            entries
        );
        assert!(store.get_translation("fresh").is_some(), "最新条目必须保留");
        store.clear_all();
    }
}
