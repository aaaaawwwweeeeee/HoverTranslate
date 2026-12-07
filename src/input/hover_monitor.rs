//! 鼠标停留检测（低频轮询，不安装全局钩子）。
//!
//! 优点：实现简单、不记录输入历史、资源可控、出错影响面小。

const MOVE_THRESHOLD_PX: i32 = 5;

#[derive(Debug, PartialEq, Eq)]
pub enum HoverEvent {
    /// 无状态变化
    None,
    /// 达到停留时间，触发取词
    Start,
    /// 鼠标移动/暂停，需要取消当前任务
    Cancel,
}

pub struct HoverMonitor {
    anchor: (i32, i32),
    dwell_start_ms: u64,
    fired: bool,
    active: bool,
}

impl HoverMonitor {
    pub fn new() -> Self {
        Self {
            anchor: (i32::MIN, i32::MIN),
            dwell_start_ms: 0,
            fired: false,
            active: false,
        }
    }

    pub fn reset(&mut self) {
        self.anchor = (i32::MIN, i32::MIN);
        self.dwell_start_ms = 0;
        self.fired = false;
        self.active = false;
    }

    /// 每 `mouse_polling_ms` 调用一次
    pub fn poll(
        &mut self,
        pos: (i32, i32),
        now_ms: u64,
        enabled: bool,
        delay_ms: u64,
        suppressed: bool,
    ) -> HoverEvent {
        if !enabled || suppressed {
            if self.active || self.fired {
                self.reset();
                return HoverEvent::Cancel;
            }
            return HoverEvent::None;
        }

        // 用 i64 计算距离：初始 anchor 是 i32::MIN，直接相减在调试构建会溢出
        let dx = (pos.0 as i64 - self.anchor.0 as i64).abs();
        let dy = (pos.1 as i64 - self.anchor.1 as i64).abs();
        let moved = self.anchor.0 == i32::MIN
            || dx > MOVE_THRESHOLD_PX as i64
            || dy > MOVE_THRESHOLD_PX as i64;

        if moved {
            let was_tracking = self.active || self.fired;
            self.anchor = pos;
            self.dwell_start_ms = now_ms;
            self.fired = false;
            self.active = true;
            return if was_tracking {
                HoverEvent::Cancel
            } else {
                HoverEvent::None
            };
        }

        if !self.fired && now_ms.saturating_sub(self.dwell_start_ms) >= delay_ms {
            self.fired = true;
            return HoverEvent::Start;
        }

        HoverEvent::None
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triggers_after_delay_once() {
        let mut m = HoverMonitor::new();
        assert_eq!(m.poll((100, 100), 1000, true, 250, false), HoverEvent::None);
        assert_eq!(m.poll((100, 100), 1100, true, 250, false), HoverEvent::None);
        assert_eq!(m.poll((100, 100), 1250, true, 250, false), HoverEvent::Start);
        // 继续停留不重复触发
        assert_eq!(m.poll((100, 100), 2000, true, 250, false), HoverEvent::None);
    }

    #[test]
    fn small_jitter_keeps_tracking() {
        let mut m = HoverMonitor::new();
        m.poll((100, 100), 1000, true, 250, false);
        assert_eq!(m.poll((103, 102), 1100, true, 250, false), HoverEvent::None);
        assert_eq!(m.poll((100, 100), 1300, true, 250, false), HoverEvent::Start);
    }

    #[test]
    fn moving_cancels() {
        let mut m = HoverMonitor::new();
        m.poll((100, 100), 1000, true, 250, false);
        m.poll((100, 100), 1300, true, 250, false);
        assert_eq!(m.poll((200, 200), 1350, true, 250, false), HoverEvent::Cancel);
    }

    #[test]
    fn disabled_cancels() {
        let mut m = HoverMonitor::new();
        m.poll((100, 100), 1000, true, 250, false);
        assert_eq!(m.poll((100, 100), 1300, false, 250, false), HoverEvent::Cancel);
        assert_eq!(m.poll((100, 100), 1400, false, 250, false), HoverEvent::None);
    }

    #[test]
    fn suppressed_does_not_trigger() {
        let mut m = HoverMonitor::new();
        m.poll((50, 50), 0, true, 100, true);
        assert_eq!(m.poll((50, 50), 500, true, 100, true), HoverEvent::None);
    }
}
