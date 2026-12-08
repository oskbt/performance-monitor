//! ウィンドウ位置の保存・復元など、Win32 API を直接使う処理。

use crate::config::WindowRect;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect,
    MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsIconic, IsWindowVisible, PostMessageW, SW_HIDE, SW_SHOW, SWP_NOACTIVATE,
    SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow, WM_CLOSE,
};

/// スレッド間で受け渡せるウィンドウハンドル（トレイのイベントハンドラから使う）。
#[derive(Clone, Copy)]
pub struct SendHwnd(isize);

impl SendHwnd {
    pub fn new(hwnd: HWND) -> Self {
        Self(hwnd.0 as isize)
    }

    pub fn get(self) -> HWND {
        HWND(self.0 as *mut _)
    }
}

pub fn is_visible(hwnd: HWND) -> bool {
    unsafe { IsWindowVisible(hwnd).as_bool() }
}

/// ウィンドウを表示して前面に出す。
pub fn show(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// ウィンドウを隠す（トレイに常駐した状態になる）。
pub fn hide(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

/// 通常の終了処理（設定の保存など）を通してアプリを閉じる。
/// 隠れている間は eframe が閉じる要求を処理しないため、いったん表示してから送る。
pub fn request_close(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

pub fn hwnd_of(handle: &impl HasWindowHandle) -> Option<HWND> {
    match handle.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
        _ => None,
    }
}

/// 現在のウィンドウ位置・サイズ（物理ピクセル）。最小化中は None。
pub fn window_rect(hwnd: HWND) -> Option<WindowRect> {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut r = RECT::default();
        GetWindowRect(hwnd, &mut r).ok()?;
        Some(WindowRect { x: r.left, y: r.top, width: r.right - r.left, height: r.bottom - r.top })
    }
}

/// 画面内に見えている必要がある最小の幅・高さ（物理ピクセル）。これだけ見えていればドラッグで戻せる。
const MIN_VISIBLE: i32 = 50;

/// 保存された位置へウィンドウを移動する。画面にほとんど映らない位置なら何もしない
/// （既定の画面中央のまま開く）。
pub fn restore_window_rect(hwnd: HWND, rect: WindowRect) -> bool {
    if rect.width < 100 || rect.height < 60 {
        return false;
    }
    let r = RECT {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.width,
        bottom: rect.y + rect.height,
    };
    unsafe {
        let monitor = MonitorFromRect(&r, MONITOR_DEFAULTTONULL);
        if monitor.is_invalid() {
            return false;
        }
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() || !visible_enough(r, info.rcWork) {
            return false;
        }
        SetWindowPos(
            hwnd,
            None,
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .is_ok()
    }
}

/// ウィンドウの高さを `delta`（物理ピクセル）だけ伸ばす。作業領域の高さを上限とし、
/// 下端が作業領域からはみ出す場合は上へずらす。
pub fn grow_height(hwnd: HWND, delta: i32) {
    unsafe {
        let mut r = RECT::default();
        if IsIconic(hwnd).as_bool() || GetWindowRect(hwnd, &mut r).is_err() {
            return;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        let (top, height) = grown_rect(r, info.rcWork, delta);
        if height == r.bottom - r.top && top == r.top {
            return;
        }
        let _ = SetWindowPos(
            hwnd,
            None,
            r.left,
            top,
            r.right - r.left,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// 高さを伸ばしたあとの (上端, 高さ)。縮めることはない。
fn grown_rect(window: RECT, work: RECT, delta: i32) -> (i32, i32) {
    let height = window.bottom - window.top;
    let new_height = (height + delta.max(0)).min(work.bottom - work.top).max(height);
    let top = if window.top + new_height > work.bottom {
        (work.bottom - new_height).max(work.top).min(window.top)
    } else {
        window.top
    };
    (top, new_height)
}

/// `window` と作業領域 `work` の重なりが、縦横とも MIN_VISIBLE 以上あるか。
fn visible_enough(window: RECT, work: RECT) -> bool {
    let w = window.right.min(work.right) - window.left.max(work.left);
    let h = window.bottom.min(work.bottom) - window.top.max(work.top);
    w >= MIN_VISIBLE && h >= MIN_VISIBLE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    const WORK: RECT = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };

    #[test]
    fn inside_is_visible() {
        assert!(visible_enough(rect(100, 100, 800, 500), WORK));
    }

    #[test]
    fn mostly_off_screen_is_not_visible() {
        // 右端に 10px だけ掛かっている
        assert!(!visible_enough(rect(1910, 100, 2610, 500), WORK));
        // タスクバーの裏（作業領域の下）にだけ掛かっている
        assert!(!visible_enough(rect(100, 1030, 800, 1430), WORK));
    }

    #[test]
    fn grow_within_work_area() {
        assert_eq!(grown_rect(rect(100, 100, 800, 500), WORK, 200), (100, 600));
    }

    #[test]
    fn grow_shifts_up_at_bottom() {
        assert_eq!(grown_rect(rect(100, 600, 800, 1000), WORK, 200), (440, 600));
    }

    #[test]
    fn grow_is_capped_by_work_area() {
        assert_eq!(grown_rect(rect(100, 100, 800, 900), WORK, 1000), (0, 1040));
    }

    #[test]
    fn partly_visible_is_enough() {
        assert!(visible_enough(rect(1800, 100, 2500, 500), WORK));
    }
}
