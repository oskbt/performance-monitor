//! タスクトレイのアイコン。左クリックで表示/非表示、右クリックでメニュー（表示切替・リスタート・終了）。

use crate::icon;
use crate::winutil::{self, SendHwnd};
use eframe::egui;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::HWND;

/// トレイメニューの「リスタート」が選ばれた。終了処理（設定の保存）の後に新しいプロセスを起動する。
pub static RESTART_REQUESTED: AtomicBool = AtomicBool::new(false);

/// トレイアイコンを作る。戻り値を破棄するとアイコンが消えるので保持すること。
///
/// イベントはメインスレッドのメッセージループから呼ばれる。ウィンドウが隠れている間は
/// egui の更新処理が動かないことがあるため、表示切替は Win32 API で直接行う。
pub fn create(hwnd: HWND, ctx: egui::Context) -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let toggle_item = MenuItem::new("表示 / 非表示", true, None);
    let restart_item = MenuItem::new("リスタート", true, None);
    let quit_item = MenuItem::new("終了", true, None);
    let menu = Menu::new();
    menu.append_items(&[
        &toggle_item,
        &PredefinedMenuItem::separator(),
        &restart_item,
        &quit_item,
    ])?;

    let size = 32;
    let tray = TrayIconBuilder::new()
        .with_tooltip("Performance Monitor")
        .with_icon(Icon::from_rgba(icon::rgba(size), size, size)?)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?;

    let hwnd = SendHwnd::new(hwnd);
    let toggle = move |ctx: &egui::Context| {
        let hwnd = hwnd.get();
        if winutil::is_visible(hwnd) {
            winutil::hide(hwnd);
        } else {
            winutil::show(hwnd);
            ctx.request_repaint();
        }
    };

    let click_ctx = ctx.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            toggle(&click_ctx);
        }
    }));

    let (toggle_id, restart_id, quit_id) =
        (toggle_item.id().clone(), restart_item.id().clone(), quit_item.id().clone());
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if event.id == toggle_id {
            toggle(&ctx);
        } else if event.id == restart_id {
            RESTART_REQUESTED.store(true, Ordering::Relaxed);
            winutil::request_close(hwnd.get());
        } else if event.id == quit_id {
            winutil::request_close(hwnd.get());
        }
    }));

    Ok(tray)
}

/// リスタートが選ばれていれば、新しいプロセスを起動する。設定を保存した後に呼ぶこと
/// （新しいプロセスは起動時に設定を読むため、先に起動すると古い位置で開いてしまう）。
pub fn spawn_if_restart_requested() {
    if !RESTART_REQUESTED.load(Ordering::Relaxed) {
        return;
    }
    if let Err(e) = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).spawn())
    {
        log::error!("リスタートできません: {e}");
    }
}
