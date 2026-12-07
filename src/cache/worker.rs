//! 缓存写入线程：2~5 秒防抖后落盘，退出时强制 flush。

use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

use super::store::CacheStore;

pub enum CacheCmd {
    /// 请求落盘（防抖）
    Save,
    Shutdown,
}

pub fn spawn(store: Arc<CacheStore>) -> Sender<CacheCmd> {
    let (tx, rx) = channel::<CacheCmd>();
    std::thread::Builder::new()
        .name("ht-cache".into())
        .spawn(move || run(store, rx))
        .ok();
    tx
}

fn run(store: Arc<CacheStore>, rx: Receiver<CacheCmd>) {
    loop {
        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(CacheCmd::Save) => {
                // 防抖：等待 3 秒内的后续写入请求合并为一次落盘
                loop {
                    match rx.recv_timeout(Duration::from_secs(3)) {
                        Ok(CacheCmd::Save) => continue,
                        Ok(CacheCmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                            store.save();
                            return;
                        }
                        Err(RecvTimeoutError::Timeout) => break,
                    }
                }
                store.save();
                // 落盘后按容量上限清理最久未使用的音频
                store.enforce_limit();
            }
            Ok(CacheCmd::Shutdown) => {
                store.save();
                return;
            }
            Err(RecvTimeoutError::Timeout) => {
                if store.is_dirty() {
                    store.save();
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                store.save();
                return;
            }
        }
    }
}
