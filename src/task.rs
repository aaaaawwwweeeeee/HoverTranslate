//! 任务编号与取消令牌（不依赖异步运行时）。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// 每个取词/翻译/发音任务共享的取消句柄
#[derive(Clone)]
pub struct TaskControl {
    pub request_id: u64,
    cancelled: Arc<AtomicBool>,
}

impl TaskControl {
    pub fn new(request_id: u64) -> Self {
        Self {
            request_id,
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// 供阻塞式网络请求轮询的取消标记
    pub fn flag(&self) -> &AtomicBool {
        &self.cancelled
    }
}

/// 单调递增的任务编号
pub struct LatestTask {
    latest: AtomicU64,
}

impl LatestTask {
    pub fn new() -> Self {
        Self {
            latest: AtomicU64::new(0),
        }
    }

    pub fn next(&self) -> u64 {
        self.latest.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn current(&self) -> u64 {
        self.latest.load(Ordering::Acquire)
    }
}

impl Default for LatestTask {
    fn default() -> Self {
        Self::new()
    }
}
