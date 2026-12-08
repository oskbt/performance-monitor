//! eframe::App の実装。

use crate::autostart;
use crate::collector;
use crate::fonts::JapaneseFonts;
use crate::tray;
use crate::config::{Config, UPDATE_INTERVALS_MS};
use crate::history::History;
use crate::ui::{self, tile::TEXT_DIM};
use crate::winutil;
use eframe::egui::{self, Rect, vec2};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::HWND;

/// 列の最小幅。ウィンドウがこれより狭いと横スクロールになる。
const MIN_COLUMN_W: f32 = 190.0;
const TILE_GAP: f32 = 6.0;
/// リサイズ操作を受け付けるウィンドウ端の幅。
const RESIZE_MARGIN: f32 = 6.0;

pub struct MonitorApp {
    config: Config,
    hwnd: Option<HWND>,
    history: Arc<Mutex<History>>,
    interval_ms: Arc<AtomicU64>,
    /// 全タイルの (ID, タイトル)。「表示項目」メニュー用。
    all_tiles: Vec<(String, String)>,
    /// Windows 起動時の自動起動。レジストリが正なので設定ファイルには保存しない。
    autostart: bool,
    fonts: JapaneseFonts,
    /// 起動後、最初のデータが揃った時点で全タイルが収まるよう高さを伸ばす。済んだら false。
    fit_height_pending: bool,
    /// タスクトレイのアイコン。破棄するとトレイから消えるため保持する。
    _tray: Option<tray_icon::TrayIcon>,
}

impl MonitorApp {
    pub fn new(cc: &eframe::CreationContext<'_>, config: Config) -> Self {
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        let fonts = JapaneseFonts::install(&cc.egui_ctx);

        let hwnd = winutil::hwnd_of(cc);
        if let (Some(hwnd), Some(rect)) = (hwnd, config.window) {
            winutil::restore_window_rect(hwnd, rect);
        }

        let tray = hwnd.and_then(|hwnd| {
            tray::create(hwnd, cc.egui_ctx.clone())
                .inspect_err(|e| log::error!("タスクトレイにアイコンを追加できません: {e}"))
                .ok()
        });

        let history = Arc::new(Mutex::new(History::new(config.history_len())));
        let interval_ms = Arc::new(AtomicU64::new(config.update_interval_ms));
        collector::spawn(cc.egui_ctx.clone(), history.clone(), interval_ms.clone());

        Self {
            config,
            hwnd,
            history,
            interval_ms,
            all_tiles: Vec::new(),
            autostart: autostart::is_enabled(),
            fonts,
            fit_height_pending: true,
            _tray: tray,
        }
    }

    /// 右クリックメニュー。`tile` はメニューを開いたタイルの ID。
    fn context_menu(&mut self, ui: &mut egui::Ui, tile: Option<&str>) {
        let before = self.config.clone();

        if let Some(id) = tile {
            if ui.button("このタイルを非表示").clicked() {
                self.config.hidden.insert(id.to_owned());
                ui.close();
            }
            ui.separator();
        }

        ui.menu_button("表示項目", |ui| {
            for (id, title) in &self.all_tiles {
                let mut shown = !self.config.hidden.contains(id);
                if ui.checkbox(&mut shown, title).changed() {
                    if shown {
                        self.config.hidden.remove(id);
                    } else {
                        self.config.hidden.insert(id.clone());
                    }
                }
            }
            ui.separator();
            if ui.button("すべて表示").clicked() {
                self.config.hidden.clear();
            }
        });
        ui.checkbox(&mut self.config.show_per_core_cpu, "CPU をスレッドごとに表示");
        ui.checkbox(&mut self.config.compact, "コンパクト表示");
        ui.separator();

        ui.checkbox(&mut self.config.locked, "ウィンドウのサイズと位置を固定");
        if ui.checkbox(&mut self.config.always_on_top, "常に最前面").changed() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                if self.config.always_on_top {
                    egui::WindowLevel::AlwaysOnTop
                } else {
                    egui::WindowLevel::Normal
                },
            ));
        }
        ui.horizontal(|ui| {
            ui.label("不透明度");
            ui.add(egui::Slider::new(&mut self.config.opacity, 0.3..=1.0).show_value(false));
        });
        ui.menu_button("更新間隔", |ui| {
            for ms in UPDATE_INTERVALS_MS {
                ui.radio_value(
                    &mut self.config.update_interval_ms,
                    ms,
                    format!("{} 秒", ms as f64 / 1000.0),
                );
            }
        });
        if ui.checkbox(&mut self.autostart, "Windows 起動時に自動起動").changed() {
            if let Err(e) = autostart::set_enabled(self.autostart) {
                log::error!("自動起動の設定に失敗しました: {e}");
            }
            // 失敗やタスクマネージャー側の設定も反映するため、レジストリから読み直す
            self.autostart = autostart::is_enabled();
        }
        ui.separator();
        if let Some(hwnd) = self.hwnd {
            if ui.button("タスクトレイに隠す").clicked() {
                ui.close();
                winutil::hide(hwnd);
            }
        }
        if ui.button("終了").clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }

        if self.config != before {
            self.config.save();
        }
    }
}

impl MonitorApp {
    /// ウィンドウの内側の高さが `needed`（論理ピクセル）に満たなければ、その分だけ伸ばす。
    /// 作業領域に収まる範囲で伸ばし、下にはみ出す場合は上へずらす。固定中は何もしない。
    fn grow_to_fit(&self, ctx: &egui::Context, needed: f32) {
        if self.config.locked {
            return;
        }
        let Some(hwnd) = self.hwnd else { return };
        let current = ctx.input(|i| i.viewport_rect().height());
        let shortage = needed - current;
        if shortage > 0.5 {
            let delta = (shortage * ctx.pixels_per_point()).ceil() as i32;
            winutil::grow_height(hwnd, delta);
        }
    }
}

impl eframe::App for MonitorApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(rect) = self.hwnd.and_then(winutil::window_rect) {
            self.config.window = Some(rect);
        }
        self.interval_ms.store(self.config.update_interval_ms, Ordering::Relaxed);

        let (columns, capacity) = {
            let mut history = self.history.lock().unwrap();
            history.set_capacity(self.config.history_len());
            (ui::build_columns(&history, &self.config), history.capacity())
        };
        // アダプタ名など OS から来る文字列に、内蔵フォントで描けない文字が無いか確認する
        self.fonts.ensure_glyphs(
            ctx,
            columns.iter().flatten().flat_map(|t| {
                [t.title.as_str(), t.value.as_str()]
                    .into_iter()
                    .chain(t.legend.iter().map(|(_, s)| s.as_str()))
                    .chain(t.details.iter().map(String::as_str))
            }),
        );
        self.all_tiles =
            columns.iter().flatten().map(|t| (t.id.clone(), t.title.clone())).collect();
        let visible: Vec<Vec<_>> = columns
            .into_iter()
            .map(|column| {
                column.into_iter().filter(|t| !self.config.hidden.contains(&t.id)).collect::<Vec<_>>()
            })
            .filter(|column| !column.is_empty())
            .collect();

        let locked = self.config.locked;
        let resizing = !locked && handle_edge_resize(ctx);
        let compact = self.config.compact;
        // データが揃ってから（GPU・ディスクなどのタイルが出てから）高さを合わせる
        let fit_height = self.fit_height_pending && self.history.lock().unwrap().latest().is_some();
        let mut content_h = None;
        // 背景は透明にしてタイルだけを見せる
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.inner_margin(TILE_GAP))
            .show(ctx, |ui| {
                ui.set_opacity(self.config.opacity);

                // 背景: ドラッグでウィンドウ移動、右クリックでメニュー
                let bg_response = ui.interact(
                    ui.max_rect(),
                    ui.id().with("background"),
                    egui::Sense::click_and_drag(),
                );
                if bg_response.drag_started() && !resizing && !locked {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                bg_response.context_menu(|ui| self.context_menu(ui, None));

                if visible.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.colored_label(TEXT_DIM, "表示する項目がありません（右クリックで設定）");
                    });
                    return;
                }

                egui::ScrollArea::both()
                    .auto_shrink(false)
                    .scroll_source(egui::scroll_area::ScrollSource {
                        drag: false,
                        ..Default::default()
                    })
                    .show(ui, |ui| {
                        let n = visible.len();
                        let avail = ui.available_width();
                        let column_w = ((avail - TILE_GAP * (n - 1) as f32) / n as f32)
                            .max(MIN_COLUMN_W);

                        // 列ごとにタイルを縦に積む
                        let heights: Vec<Vec<f32>> = visible
                            .iter()
                            .map(|column| {
                                column
                                    .iter()
                                    .map(|t| t.height(ui.painter(), compact, column_w))
                                    .collect()
                            })
                            .collect();
                        let total_h = heights
                            .iter()
                            .map(|hs| hs.iter().sum::<f32>() + TILE_GAP * (hs.len() - 1) as f32)
                            .fold(0.0, f32::max);
                        content_h = Some(total_h);
                        let total_w = column_w * n as f32 + TILE_GAP * (n - 1) as f32;
                        let (area, _) =
                            ui.allocate_exact_size(vec2(total_w, total_h), egui::Sense::hover());

                        for (i, (column, hs)) in visible.iter().zip(&heights).enumerate() {
                            let x = area.left() + i as f32 * (column_w + TILE_GAP);
                            let mut y = area.top();
                            for (tile, &h) in column.iter().zip(hs) {
                                let rect = Rect::from_min_size(egui::pos2(x, y), vec2(column_w, h));
                                y += h + TILE_GAP;
                                let response = tile.draw(ui, rect, compact, capacity);
                                if response.drag_started() && !resizing && !locked {
                                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                                }
                                response.context_menu(|ui| self.context_menu(ui, Some(&tile.id)));
                            }
                        }
                    });
            });

        if fit_height && let Some(total_h) = content_h {
            self.fit_height_pending = false;
            self.grow_to_fit(ctx, total_h + TILE_GAP * 2.0);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.config.save();
        tray::spawn_if_restart_requested();
    }
}

/// ウィンドウ端でのリサイズ（ヘッダーレスなので自前で処理する）。端でマウスを押したら true を返す。
fn handle_edge_resize(ctx: &egui::Context) -> bool {
    use egui::{CursorIcon, ResizeDirection as D};

    let (pos, rect, pressed) =
        ctx.input(|i| (i.pointer.hover_pos(), i.viewport_rect(), i.pointer.primary_pressed()));
    let Some(pos) = pos else { return false };

    let left = pos.x - rect.left() < RESIZE_MARGIN;
    let right = rect.right() - pos.x < RESIZE_MARGIN;
    let top = pos.y - rect.top() < RESIZE_MARGIN;
    let bottom = rect.bottom() - pos.y < RESIZE_MARGIN;
    let (direction, cursor) = match (left, right, top, bottom) {
        (true, _, true, _) => (D::NorthWest, CursorIcon::ResizeNorthWest),
        (_, true, true, _) => (D::NorthEast, CursorIcon::ResizeNorthEast),
        (true, _, _, true) => (D::SouthWest, CursorIcon::ResizeSouthWest),
        (_, true, _, true) => (D::SouthEast, CursorIcon::ResizeSouthEast),
        (true, ..) => (D::West, CursorIcon::ResizeWest),
        (_, true, ..) => (D::East, CursorIcon::ResizeEast),
        (_, _, true, _) => (D::North, CursorIcon::ResizeNorth),
        (.., true) => (D::South, CursorIcon::ResizeSouth),
        _ => return false,
    };

    ctx.set_cursor_icon(cursor);
    if pressed {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
    }
    pressed
}
