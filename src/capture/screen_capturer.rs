//! 局部屏幕捕获（BitBlt）。
//!
//! - 只截取鼠标附近的小区域，按需执行，绝不持续采集；
//! - 位图只存在于内存，OCR 完成后立即释放；
//! - 不写盘、不保存历史。

use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
    GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS,
    HGDIOBJ, SRCCOPY,
};

use crate::model::ScreenRect;

/// 捕获结果（BGRA，自上而下排列）
pub struct CapturedImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub origin_x: i32,
    pub origin_y: i32,
}

impl CapturedImage {
    /// 粗略判断是否几乎纯黑（DRM/独占全屏常见现象）
    pub fn looks_blank(&self) -> bool {
        if self.bgra.len() < 4 {
            return true;
        }
        let total_pixels = self.width as usize * self.height as usize;
        if total_pixels == 0 {
            return true;
        }
        // 采样最多 2000 个像素
        let step = (total_pixels / 2000).max(1);
        let mut dark = 0usize;
        let mut sampled = 0usize;
        let mut idx = 0usize;
        while idx < total_pixels {
            let off = idx * 4;
            let b = self.bgra[off] as u32;
            let g = self.bgra[off + 1] as u32;
            let r = self.bgra[off + 2] as u32;
            if r + g + b < 24 {
                dark += 1;
            }
            sampled += 1;
            idx += step;
        }
        sampled > 0 && dark * 100 / sampled >= 99
    }
}

/// 截取屏幕物理像素区域
pub fn capture_region(rect: ScreenRect) -> Result<CapturedImage, String> {
    let width = rect.width();
    let height = rect.height();
    // 悬停取词只截小区域，截图翻译允许整块文本区域；
    // 上限用于避免异常坐标导致巨量内存分配。
    if width <= 0 || height <= 0 || width > 4096 || height > 4096 {
        return Err("截图区域不合法".into());
    }

    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err("无法获取屏幕设备上下文".into());
        }

        let mem = CreateCompatibleDC(screen);
        if mem.is_invalid() {
            ReleaseDC(None, screen);
            return Err("无法创建内存设备上下文".into());
        }

        let bitmap = CreateCompatibleBitmap(screen, width, height);
        if bitmap.is_invalid() {
            // 内存 DC 必须用 DeleteDC 释放（DeleteObject 对 DC 无效，会泄漏）
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            return Err("无法创建兼容位图".into());
        }

        let old = SelectObject(mem, HGDIOBJ(bitmap.0));

        let blt = BitBlt(
            mem,
            0,
            0,
            width,
            height,
            screen,
            rect.left,
            rect.top,
            SRCCOPY | CAPTUREBLT,
        );

        if blt.is_err() {
            SelectObject(mem, old);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            return Err("屏幕拷贝失败".into());
        }

        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // 负数表示自上而下，避免再翻转
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: (width * height * 4) as u32,
            ..Default::default()
        };

        let mut buffer = vec![0u8; (width * height * 4) as usize];
        let lines = GetDIBits(
            mem,
            bitmap,
            0,
            height as u32,
            Some(buffer.as_mut_ptr() as *mut core::ffi::c_void),
            &mut info,
            DIB_RGB_COLORS,
        );

        SelectObject(mem, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);

        if lines == 0 {
            return Err("读取位图数据失败".into());
        }

        Ok(CapturedImage {
            width: width as u32,
            height: height as u32,
            bgra: buffer,
            origin_x: rect.left,
            origin_y: rect.top,
        })
    }
}
