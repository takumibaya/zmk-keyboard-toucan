//! Rendering: toolbar, navigation, keyboard figure, inspector, status bar.

use crate::keys::{self, Category, KeyEntry, MODIFIERS};
use crate::model::*;
use crate::ext_model;
use crate::presets;
use crate::{Busy, Conn, Editor, Nav, Op};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable, TitleBar};
use gpui_kit::base::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::rc::Rc;
use toucan_studio_probe::{hit_test, key_corners, layout_extent, rounded_polygon};
use zmk_studio_api::{Behavior, BehaviorRole};

const ACCENT: u32 = 0x007aff;
const ACCENT_BG: u32 = 0xe6f0ff;
const TEXT: u32 = 0x1d1d1f;
const DIM: u32 = 0x6e6e73;
const BORDER: u32 = 0xc8c8cc;
const KEY_BORDER: u32 = 0xcfcfd6;
const BAR: u32 = 0xf1f1f4;
const PANEL: u32 = 0xfbfbfd;
const WARN: u32 = 0xc35f00;
const PURPLE: u32 = 0x5b3fc4;
const PURPLE_BG: u32 = 0xf0ecfd;
const PURPLE_BORDER: u32 = 0xd6cdf5;
const MUTED_BG: u32 = 0xf6f6f8;
const MUTED_FG: u32 = 0xa0a0a8;
const GREEN: u32 = 0x28c840;
const RED: u32 = 0xc62828;
const GREEN_TEXT: u32 = 0x1e7a34;

mod ext_view;

const NAV_WIDTH: f32 = 176.0;
const INSPECTOR_WIDTH: f32 = 360.0;
const BOARD_PAD: f32 = 20.0;
const PALETTE_MIN: f32 = 170.0;

fn col(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn pill(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(10.))
        .py(px(1.5))
        .rounded_full()
        .border_1()
        .text_size(px(11.5))
        .cursor_pointer()
        .map(|d| if on { d.bg(col(ACCENT)).border_color(col(ACCENT)).text_color(white()) } else { d.bg(white()).border_color(col(BORDER)).text_color(col(TEXT)) })
        .when(!enabled, |d| d.opacity(0.45).cursor_default())
        .child(label.into())
}

fn section(title: &str) -> Div {
    div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(col(DIM)).mt(px(2.)).child(title.to_string())
}

fn note(text: impl Into<SharedString>) -> Div {
    div().text_size(px(10.5)).text_color(col(DIM)).child(text.into())
}

fn cap_colors(style: CapStyle) -> (Hsla, Hsla, Hsla) {
    match style {
        CapStyle::Normal | CapStyle::UserDef => (white(), col(KEY_BORDER), col(TEXT)),
        CapStyle::Layer => (col(PURPLE_BG), col(PURPLE_BORDER), col(PURPLE)),
        CapStyle::Muted => (col(MUTED_BG), col(KEY_BORDER), col(MUTED_FG)),
    }
}

/// A keycap-like swatch for the legend, list rows and the preview.
fn swatch(cap: &Cap, size: f32, dashed: bool) -> Div {
    let (bg, border, fg) = cap_colors(cap.style);
    let inner = size - 4.0;
    let user = cap.style == CapStyle::UserDef;
    let main_size = if user { size * 0.24 } else { size * 0.34 };
    let (main, main_px) = fit_caption(&cap.main, inner, main_size, main_size * 0.85);
    let mut d = div()
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .bg(bg)
        .border_1()
        .border_color(if dashed { col(ACCENT) } else { border })
        .text_color(fg)
        .overflow_hidden()
        .child(div().text_size(px(main_px)).font_weight(FontWeight::SEMIBOLD).line_height(relative(1.1)).whitespace_nowrap().child(main));
    if dashed {
        d = d.border_dashed().bg(col(ACCENT_BG));
    }
    if let Some(sub) = &cap.sub {
        let sub_px = if user { size * 0.24 } else { size * 0.22 };
        let (sub, sub_px) = fit_caption(sub, inner, sub_px, sub_px * 0.85);
        d = d.child(
            div()
                .text_size(px(sub_px))
                .line_height(relative(1.1))
                .text_color(if cap.sub_is_layer || cap.style == CapStyle::Layer { col(PURPLE) } else if user { col(TEXT) } else { col(DIM) })
                .child(sub),
        );
    }
    d
}

/// Palette tile: up to two wrapped lines, fixed 44px height, text never overflows.
fn wide_tile(layout: &TileLayout) -> Div {
    div()
        .w(px(layout.width))
        .h(px(44.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .bg(white())
        .border_1()
        .border_color(col(KEY_BORDER))
        .text_color(col(TEXT))
        .overflow_hidden()
        .children(layout.lines.iter().map(|line| {
            div().text_size(px(layout.size)).font_weight(FontWeight::SEMIBOLD).line_height(relative(1.1)).whitespace_nowrap().child(line.clone())
        }))
}

/// Packed palette rows kept between renders.
pub struct PaletteCache {
    query: String,
    cat: Option<Category>,
    width: u32,
    tiles: Rc<Vec<&'static KeyEntry>>,
    rows: Rc<Vec<std::ops::Range<usize>>>,
    layouts: Rc<Vec<TileLayout>>,
}

fn is_ascii_digit_key(key: &str) -> Option<usize> {
    key.chars().next().and_then(|c| c.to_digit(10)).map(|d| d as usize).filter(|_| key.len() == 1)
}

struct KeyPaint {
    outline: Vec<(f32, f32)>,
    ring: Option<Vec<(f32, f32)>>,
    dot: Option<(f32, f32)>,
    fill: Hsla,
    border: Hsla,
    border_width: f32,
    dashed: bool,
}

fn points(origin: Point<Pixels>, pts: &[(f32, f32)]) -> Vec<Point<Pixels>> {
    pts.iter().map(|&(x, y)| point(origin.x + px(x), origin.y + px(y))).collect()
}

fn paint_fill(window: &mut Window, pts: &[Point<Pixels>], color: Hsla) {
    let mut path = PathBuilder::fill();
    path.move_to(pts[0]);
    for p in &pts[1..] {
        path.line_to(*p);
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn paint_stroke(window: &mut Window, pts: &[Point<Pixels>], width: f32, color: Hsla, dashed: bool) {
    let mut path = PathBuilder::stroke(px(width));
    if dashed {
        path = path.dash_array(&[px(4.), px(3.)]);
    }
    path.move_to(pts[0]);
    for p in &pts[1..] {
        path.line_to(*p);
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

impl KeyPaint {
    fn paint(&self, origin: Point<Pixels>, window: &mut Window) {
        if let Some(ring) = &self.ring {
            paint_stroke(window, &points(origin, ring), 3.0, col(ACCENT).opacity(0.22), false);
        }
        let outline = points(origin, &self.outline);
        paint_fill(window, &outline, self.fill);
        paint_stroke(window, &outline, self.border_width, self.border, self.dashed);
        if let Some((cx, cy)) = self.dot {
            let circle: Vec<_> = (0..12)
                .map(|i| {
                    let a = i as f32 / 12.0 * std::f32::consts::TAU;
                    (cx + 3.5 * a.cos(), cy + 3.5 * a.sin())
                })
                .collect();
            paint_fill(window, &points(origin, &circle), col(WARN));
        }
    }
}

fn scale_about(pts: &[[f32; 2]; 4], factor_px: f32, unit: f32) -> [[f32; 2]; 4] {
    let center = [pts.iter().map(|p| p[0]).sum::<f32>() / 4.0, pts.iter().map(|p| p[1]).sum::<f32>() / 4.0];
    let factor = ((unit + factor_px) / unit).max(0.1);
    pts.map(|p| [center[0] + (p[0] - center[0]) * factor, center[1] + (p[1] - center[1]) * factor])
}

/// Drag preview: the same keycap look as the tile (or nothing when the drag carries nothing).
///
/// GPUI puts a drag preview at `pointer − cursor_offset`, where the offset is measured from the element that started
/// the drag. A key on the board is not an element (the whole board is one), so that origin is the board's corner and
/// the preview would trail the pointer by the key's position on the board. `centered` carries the offset so the
/// preview can cancel it and sit with its centre under the pointer, whichever key (rotated or not) was grabbed.
struct Ghost {
    cap: Option<Cap>,
    centered: Option<Point<Pixels>>,
}

const GHOST_SIZE: f32 = 44.0;

/// How far to move a preview so that its centre is at the pointer, given GPUI's `cursor_offset`.
fn ghost_shift(cursor_offset: Point<Pixels>) -> (f32, f32) {
    (f32::from(cursor_offset.x) - GHOST_SIZE / 2.0, f32::from(cursor_offset.y) - GHOST_SIZE / 2.0)
}

impl Ghost {
    fn new(cap: Option<Cap>) -> Self {
        Self { cap, centered: None }
    }
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match &self.cap {
            Some(cap) => {
                let swatch = swatch(cap, GHOST_SIZE, false).opacity(0.92);
                match self.centered {
                    Some(offset) => {
                        let (dx, dy) = ghost_shift(offset);
                        div().relative().left(px(dx)).top(px(dy)).child(swatch).into_any_element()
                    }
                    None => swatch.into_any_element(),
                }
            }
            None => div().into_any_element(),
        }
    }
}

impl Editor {
    pub fn filtered(&self, cx: &App) -> Vec<&'static KeyEntry> {
        keys::search(&self.search.read(cx).value(), self.category)
    }

    pub fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let uses_list = match (&self.draft, self.catalog()) {
            (Some(d), Some(c)) => d.uses_key_list(c),
            _ => false,
        };
        if uses_list {
            let query_given = !self.search.read(cx).value().trim().is_empty();
            let target = if self.cursor_on { Some(self.cursor) } else { query_given.then_some(0) };
            if let Some(entry) = target.and_then(|i| self.filtered(cx).get(i).copied())
                && self.draft.as_ref().and_then(Draft::selected_key) != Some(entry.usage)
            {
                self.pick_key(entry.usage, cx);
                return;
            }
        }
        self.apply(window, cx);
    }

    fn typing(&self, window: &Window, cx: &App) -> bool {
        self.search.focus_handle(cx).is_focused(window)
            || self.amount.focus_handle(cx).is_focused(window)
            || self.args.iter().any(|a| a.focus_handle(cx).is_focused(window))
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, mods) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let typing = self.typing(window, cx);
        if mods.platform {
            match key {
                "s" => self.confirm_save(window, cx),
                "z" if !typing => self.undo_drafts(cx),
                "c" if !typing => self.copy(cx),
                "v" if !typing => self.paste(cx),
                k => {
                    if let Some(n) = is_ascii_digit_key(k) {
                        self.set_layer(n, window, cx);
                    }
                }
            }
            return;
        }
        match key {
            "escape" => self.cancel_draft(window, cx),
            "enter" if !typing => self.enter(window, cx),
            "down" | "up" => {
                let len = self.filtered(cx).len();
                if len > 0 {
                    self.cursor = if key == "down" { (self.cursor + 1).min(len - 1) } else { self.cursor.saturating_sub(1) };
                    self.cursor_on = true;
                    self.list_scroll.scroll_to_item(self.cursor, ScrollStrategy::Nearest);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn hit(&self, position: Point<Pixels>) -> Option<usize> {
        let snapshot = self.snapshot.as_ref()?;
        let layout_keys = &snapshot.layout().keys;
        let ext = layout_extent(layout_keys);
        let unit = self.unit.get();
        let origin = self.board.get().origin;
        let x = (f32::from(position.x - origin.x) - BOARD_PAD) / unit + ext[0];
        let y = (f32::from(position.y - origin.y) - BOARD_PAD) / unit + ext[1];
        hit_test(layout_keys, [x, y])
    }

    fn state_label(&self) -> &'static str {
        if self.demo {
            return "デモ（書き込み無効）";
        }
        match self.conn {
            Conn::Loading => "確認中",
            Conn::Disconnected(_) => "未接続",
            Conn::Locked => "ロック中",
            Conn::Failed(_) => "通信エラー",
            Conn::Ready => "解除済み",
        }
    }

    // ------------------------------------------------------------ title bar

    fn chip(&self) -> Div {
        let dot = |hex: u32| div().w(px(8.)).h(px(8.)).rounded_full().bg(col(hex));
        let (lead, text): (AnyElement, String) = if let Some(busy) = self.busy {
            (
                Spinner::new().into_any_element(),
                if busy == Busy::Reading { "読み込み中…".into() } else { "通信中…".into() },
            )
        } else if self.demo {
            (dot(ACCENT).into_any_element(), "デモ ・ 書き込み無効".into())
        } else if self.id.is_empty() {
            (dot(MUTED_FG).into_any_element(), "接続先を選んでください".into())
        } else {
            match &self.conn {
                Conn::Loading => (Spinner::new().into_any_element(), "読み込み中…".into()),
                Conn::Disconnected(_) => (dot(MUTED_FG).into_any_element(), "未接続".into()),
                Conn::Locked => (dot(WARN).into_any_element(), "ロック中".into()),
                Conn::Failed(_) => (dot(RED).into_any_element(), "通信エラー".into()),
                Conn::Ready => (dot(GREEN).into_any_element(), format!("{} ・ 接続中 ・ 解除済み", if self.device_name.is_empty() { "Toucan" } else { &self.device_name })),
            }
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .px(px(12.))
            .py(px(3.))
            .rounded_full()
            .border_1()
            .border_color(col(BORDER))
            .bg(white())
            .text_size(px(12.))
            .child(lead)
            .child(text)
    }

    fn title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dirty = self.snapshot.as_ref().is_some_and(|s| s.dirty);
        let n_drafts = self.drafts.len();
        let can = self.writable();
        let ext_mask = self.ext_unsaved();
        let unsaved_tag = ext_model::unsaved_label(dirty, ext_mask);
        let any_unsaved = dirty || ext_mask != 0;
        let chip_tip = format!(
            "接続先: {}　最終読み込み: {}",
            if self.demo { "デモデータ".to_string() } else { self.id.clone() },
            self.snapshot.as_ref().map(|s| s.loaded_at.clone()).unwrap_or_else(|| "—".into())
        );
        let _ = window;
        TitleBar::new().border_0().bg(col(BAR)).child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .pr(px(16.))
                .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("Toucan Studio"))
                .child(
                    self.chip()
                        .id("chip")
                        .when(!self.demo, |d| d.cursor_pointer().on_click(cx.listener(|this, _, _, cx| this.open_device_picker(cx))))
                        .tooltip(move |window, cx| Tooltip::new(format!("{chip_tip}{}", if cx.has_active_drag() { "" } else { "（クリックで接続先を選ぶ）" })).build(window, cx)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(n_drafts > 0, |d| d.child(Tag::info().child(format!("下書き {n_drafts}件（未適用）"))))
                        .when_some(unsaved_tag, |d, text| {
                            let tip = format!("適用済みで未保存: {}", ext_model::save_summary(0, dirty, ext_mask).iter().map(|l| l.split(':').next().unwrap_or("").to_string()).collect::<Vec<_>>().join("・"));
                            d.child(div().id("unsaved-tag").child(Tag::warning().child(text)).tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)))
                        })
                        .when(self.snapshot.is_some() && self.conn != Conn::Ready && !self.demo, |d| d.child(Tag::secondary().child("読み取り専用")))
                        .child(
                            Button::new("reload")
                                .label("↻")
                                .tooltip("再読み込み")
                                .disabled(self.busy.is_some() || self.demo)
                                .on_click(cx.listener(|this, _, _, cx| this.run(Op::Read, cx))),
                        )
                        .child(
                            Button::new("cancel-drafts")
                                .label("取消")
                                .tooltip("下書き（未適用）をすべて取り消します。キーボードは変わりません")
                                .disabled(n_drafts == 0)
                                .on_click(cx.listener(|this, _, _, cx| this.cancel_drafts(cx))),
                        )
                        .child(
                            Button::new("apply-drafts")
                                .label("適用")
                                .tooltip("下書きをキーボードへ送ります。すぐ使えますが、保存するまでは再起動で元に戻ります")
                                .disabled(n_drafts == 0 || !can)
                                .on_click(cx.listener(|this, _, window, cx| this.apply_drafts(window, cx))),
                        )
                        .child(
                            Button::new("discard")
                                .label("破棄")
                                .tooltip("適用済みで未保存の変更（キー割り当て・同時押し・マクロ・タッチパッド）を、最後に保存した状態へ戻します（下書きは残ります）")
                                .disabled(!(can && any_unsaved))
                                .on_click(cx.listener(|this, _, window, cx| this.confirm_discard(window, cx))),
                        )
                        .child(
                            Button::new("save")
                                .primary()
                                .label("保存")
                                .tooltip("下書きがあれば先に適用してから、未保存のキー割り当て・同時押し・マクロ・タッチパッドをまとめてキーボードに保存します。保存後は取り消せません（⌘S）")
                                .disabled(!(can && (any_unsaved || n_drafts > 0)))
                                .on_click(cx.listener(|this, _, window, cx| this.confirm_save(window, cx))),
                        ),
                ),
        )
    }

    // ------------------------------------------------------------ left nav

    fn nav_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ext_state = &self.ext;
        let item = |nav: Nav, label: &'static str, feature: u32, cx: &mut Context<Self>| {
            let on = self.nav == nav;
            let unsupported = feature != 0 && matches!(ext_state, ext_model::Ext::Unsupported(_));
            let unsaved = feature != 0 && self.ext_unsaved() & feature != 0;
            div()
                .id(label)
                .flex()
                .items_center()
                .justify_between()
                .px(px(8.))
                .py(px(6.))
                .rounded(px(7.))
                .cursor_pointer()
                .when(on, |d| d.bg(col(ACCENT_BG)).text_color(col(ACCENT)).font_weight(FontWeight::SEMIBOLD))
                .when(!on && unsupported, |d| d.text_color(col(0x9a9aa1)))
                .child(label)
                .when(unsupported, |d| d.child(Tag::secondary().small().child("未対応")))
                .when(unsaved, |d| d.child(div().w(px(8.)).h(px(8.)).rounded_full().bg(col(WARN))))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.nav = nav;
                    if this.picker_target != crate::PickerTarget::Key {
                        this.cancel_draft(window, cx);
                    }
                    if nav == Nav::Presets {
                        this.refresh_presets();
                    }
                    cx.notify();
                }))
        };
        let lock = if self.demo { "デモ" } else { self.state_label() };
        div()
            .w(px(NAV_WIDTH))
            .flex_shrink_0()
            .h_full()
            .bg(col(BAR))
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_size(px(13.))
            .child(div().text_size(px(11.)).text_color(col(DIM)).font_weight(FontWeight::SEMIBOLD).ml(px(8.)).mb(px(6.)).child("編集"))
            .child(item(Nav::Keys, "キー割り当て", 0, cx))
            .child(item(Nav::Presets, "プリセット", 0, cx))
            .child(item(Nav::Combo, "同時押し", crate::rpc::FEATURE_COMBO, cx))
            .child(item(Nav::Macro, "マクロ", crate::rpc::FEATURE_MACRO, cx))
            .child(item(Nav::Touchpad, "タッチパッド", crate::rpc::FEATURE_POINTER, cx))
            .child(
                div()
                    .mt_auto()
                    .px(px(8.))
                    .text_size(px(11.))
                    .text_color(col(DIM))
                    .line_height(relative(1.6))
                    .child("接続先")
                    .child(div().text_color(col(TEXT)).font_weight(FontWeight::SEMIBOLD).child("Toucan（Bluetooth）"))
                    .child(format!("Studio: {lock}")),
            )
    }

    // ------------------------------------------------------------ center

    fn layer_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.snapshot.as_ref().unwrap();
        div()
            .id("layers")
            .flex()
            .items_center()
            .gap(px(6.))
            .overflow_x_scroll()
            .children(snapshot.keymap.layers.iter().enumerate().map(|(i, layer)| {
                let on = i == self.layer;
                let label = div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .line_height(relative(1.))
                    .child(div().text_size(px(10.)).opacity(0.75).child(i.to_string()))
                    .child(div().child(layer.name.clone()));
                pill(("layer", i), "", on, true)
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .py(px(0.))
                    .child(label)
                    .flex_shrink_0()
                    .on_click(cx.listener(move |this, _, window, cx| this.set_layer(i, window, cx)))
            }))
            .child(div().flex_shrink_0().ml_auto().pl_3().text_size(px(10.5)).text_color(col(DIM)).child("⌘0–⌘9 で切替"))
    }

    fn board(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(snapshot) = self.snapshot.as_ref() else { return div().into_any_element() };
        let layout_keys = &snapshot.layout().keys;
        let ext = layout_extent(layout_keys);
        let vp = window.viewport_size();
        let avail_w = f32::from(vp.width) - NAV_WIDTH - INSPECTOR_WIDTH - 48.0 - 2.0 * BOARD_PAD - 4.0;
        // Title bar 34, status bar 28, pane padding 40, layer bar ~30, legend ~70 (two rows when narrow), gaps 28.
        let avail_h = f32::from(vp.height) - 34.0 - 28.0 - 40.0 - 30.0 - 70.0 - 28.0 - 2.0 * BOARD_PAD - 4.0 - PALETTE_MIN - 14.0;
        let unit = (avail_w / (ext[2] - ext[0])).min(avail_h / (ext[3] - ext[1])).clamp(30.0, 72.0);
        self.unit.set(unit);
        let (bw, bh) = ((ext[2] - ext[0]) * unit + 2.0 * BOARD_PAD, (ext[3] - ext[1]) * unit + 2.0 * BOARD_PAD);
        let layers = snapshot.layer_list();
        let layer_id = snapshot.keymap.layers[self.layer].id;
        let pending = self.pending();
        let dragging = cx.has_active_drag();
        let can_write = true;
        // A board key is being dragged over another board key: both show ⇄ (the swap partner).
        let swap_pair = if dragging { self.swap_from.zip(self.drop_target).filter(|(a, b)| a != b) } else { None };
        let drag_payload = DragBinding {
            binding: self.hover.and_then(|i| snapshot.binding(self.layer, i)),
            cap: self
                .hover
                .and_then(|i| self.staged_binding(layer_id, i).map(|b| decode(&snapshot.catalog, &b)).or_else(|| snapshot.assignment(self.layer, i)))
                .map(|a| a.cap(&layers))
                .unwrap_or_default(),
            source: DragSource::Board(self.hover.unwrap_or(0)),
        };
        let to_px = |p: [f32; 2]| ((p[0] - ext[0]) * unit + BOARD_PAD, (p[1] - ext[1]) * unit + BOARD_PAD);
        let cap_w = unit * 0.875 - 4.0;

        let mut paints = Vec::new();
        let mut labels = Vec::new();
        for (i, key) in layout_keys.iter().enumerate() {
            let corners = key_corners(key);
            let selected = self.selected == Some(i);
            let staged = self.staged_binding(layer_id, i).map(|b| decode(&snapshot.catalog, &b));
            let draft_here = if selected { pending.clone().or(staged) } else { staged };
            let assignment = draft_here.clone().or_else(|| snapshot.assignment(self.layer, i)).unwrap_or(Assignment::NoKey);
            let cap = assignment.cap(&layers);
            let (bg, border, fg) = cap_colors(cap.style);
            let hovered = self.hover == Some(i);
            let in_swap = swap_pair.is_some_and(|(a, b)| a == i || b == i);
            let cap = if in_swap { Cap { main: "⇄".into(), sub: None, style: CapStyle::Normal, sub_is_layer: false } } else { cap };
            let (fill, border_color, border_width) = if dragging && self.drop_target == Some(i) {
                if can_write { (col(0xcfe3ff), col(ACCENT), 3.0) } else { (col(0xfde7e7), col(RED), 2.0) }
            } else if selected {
                (col(ACCENT_BG), col(ACCENT), 2.0)
            } else if draft_here.is_some() {
                (col(0xf0f6ff), col(ACCENT), 1.5)
            } else if hovered {
                (col(0xededf2), border, 1.0)
            } else {
                (bg, border, 1.0)
            };
            let inset = scale_about(&corners, -6.0, unit);
            let outline: Vec<(f32, f32)> = rounded_polygon(&inset, 7.0 / unit, 4).into_iter().map(to_px).collect();
            let ring = selected.then(|| rounded_polygon(&scale_about(&corners, -1.0, unit), 8.0 / unit, 4).into_iter().map(to_px).collect());
            let dot = (self.unsaved.contains(&(layer_id, i)) && !selected).then(|| {
                let tr = to_px(inset[1]);
                let tl = to_px(inset[0]);
                let bl = to_px(inset[3]);
                let ux = (tl.0 - tr.0, tl.1 - tr.1);
                let uy = (bl.0 - tl.0, bl.1 - tl.1);
                let (lx, ly) = ((ux.0 * ux.0 + ux.1 * ux.1).sqrt(), (uy.0 * uy.0 + uy.1 * uy.1).sqrt());
                (tr.0 + ux.0 / lx * 6.0 + uy.0 / ly * 6.0, tr.1 + ux.1 / lx * 6.0 + uy.1 / ly * 6.0)
            });
            paints.push(KeyPaint { outline, ring, dot, fill, border: border_color, border_width, dashed: draft_here.is_some() });

            let center = to_px([corners.iter().map(|p| p[0]).sum::<f32>() / 4.0, corners.iter().map(|p| p[1]).sum::<f32>() / 4.0]);
            let user = cap.style == CapStyle::UserDef;
            let k = unit / 48.0;
            let main_size = (if user { 12.0 } else if cap.sub.is_some() { 13.0 } else { 14.0 }) * k;
            let main_text = truncate_chars(&cap.main, 6);
            let (main, main_px) = fit_caption(&main_text, cap_w, main_size, main_size * 0.85);
            let label_color = if selected { col(TEXT) } else { fg };
            labels.push(
                div()
                    .absolute()
                    .left(px(center.0 - unit * 0.5))
                    .top(px(center.1 - unit * 0.5))
                    .w(px(unit))
                    .h(px(unit))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .text_color(label_color)
                    .child(div().text_size(px(main_px)).font_weight(if user { FontWeight::MEDIUM } else { FontWeight::SEMIBOLD }).line_height(relative(1.15)).whitespace_nowrap().child(main))
                    .when_some(cap.sub.clone(), |d, sub| {
                        let sub_size = 10.0 * k;
                        let (sub, sub_px) = fit_caption(&truncate_chars(&sub, 6), cap_w, sub_size, sub_size * 0.85);
                        d.child(
                            div()
                                .text_size(px(sub_px))
                                .line_height(relative(1.15))
                                .mt(px(1.))
                                .whitespace_nowrap()
                                .text_color(if cap.sub_is_layer || cap.style == CapStyle::Layer { col(PURPLE) } else { col(DIM) })
                                .child(sub),
                        )
                    }),
            );
        }

        // Hover tooltip: above the key (below when there is no room), clamped to the board, never during a drag.
        let tooltip = self.hover_shown.filter(|_| !dragging).and_then(|i| {
            let key = layout_keys.get(i)?;
            let corners = scale_about(&key_corners(key), -6.0, unit).map(to_px);
            let (top, bottom) = (corners.iter().map(|p| p.1).fold(f32::MAX, f32::min), corners.iter().map(|p| p.1).fold(f32::MIN, f32::max));
            let center_x = corners.iter().map(|p| p.0).sum::<f32>() / 4.0;
            let device = snapshot.assignment(self.layer, i)?;
            let staged = self.staged_binding(layer_id, i).map(|b| decode(&snapshot.catalog, &b));
            let layer_label = layers.iter().find(|(id, _)| *id == layer_id).map(|(_, n)| n.clone()).unwrap_or_default();
            let lines = key_tooltip(i, layout_keys.len(), &layer_label, &device, staged.as_ref(), &layers);
            let width = lines.iter().map(|l| tile_text_width_pub(l, 12.0)).fold(0.0_f32, f32::max).clamp(120.0, 340.0) + 20.0;
            let per_line = |l: &String| (tile_text_width_pub(l, 12.0) / (width - 20.0)).ceil().max(1.0);
            let height = lines.iter().map(per_line).sum::<f32>() * 16.0 + 14.0;
            let y = if top - height - 6.0 >= -30.0 { top - height - 6.0 } else { bottom + 6.0 };
            let x = (center_x - width / 2.0).clamp(0.0, (bw - width).max(0.0));
            Some(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(width))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(col(BORDER))
                    .bg(white())
                    .shadow_md()
                    .text_size(px(12.))
                    .text_color(col(TEXT))
                    .children(lines.into_iter().enumerate().map(|(n, l)| {
                        div().line_height(px(16.)).when(n == 0, |d| d.text_color(col(DIM)).text_size(px(10.5))).when(n == 2, |d| d.text_color(col(DIM))).child(l)
                    })),
            )
        });
        let board_cell = self.board.clone();
        div()
            .mx_auto()
            .w(px(bw))
            .h(px(bh))
            .relative()
            .child(canvas(
                move |bounds, _, _| {
                    board_cell.set(bounds);
                    bounds
                },
                move |bounds, _, window, _| {
                    for key in &paints {
                        key.paint(bounds.origin, window);
                    }
                },
            )
            .absolute()
            .size_full())
            .children(labels)
            .children(tooltip)
            .child(
                div()
                    .id("board-hit")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .cursor_pointer()
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !hovered {
                            this.set_hover(None, cx);
                        }
                    }))
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        let hit = this.hit(event.position);
                        this.set_hover(hit, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            window.focus(&this.focus.clone(), cx);
                            if let Some(hit) = this.hit(event.position) {
                                this.select(Some(hit), window, cx);
                            }
                        }),
                    )
                    .on_drag(drag_payload, |d, offset, _, cx| {
                        let cap = d.binding.map(|_| d.cap.clone());
                        cx.new(|_| Ghost { cap, centered: Some(offset) })
                    })
                    .on_drag_move::<DragKey>(cx.listener(|this, event: &DragMoveEvent<DragKey>, _, cx| {
                        this.swap_from = None;
                        this.drag_over_board(event.event.position, cx)
                    }))
                    .on_drag_move::<DragBinding>(cx.listener(|this, event: &DragMoveEvent<DragBinding>, _, cx| {
                        this.swap_from = match event.drag(cx).source {
                            DragSource::Board(i) => Some(i),
                            DragSource::Slot(_) => None,
                        };
                        this.drag_over_board(event.event.position, cx)
                    }))
                    .on_drop::<DragKey>(cx.listener(|this, dragged: &DragKey, _, cx| {
                        let binding = match this.catalog() {
                            Some(catalog) => key_binding(catalog, dragged.usage),
                            None => Err("キーボードを読み込んでいません".to_string()),
                        };
                        this.write_dropped(binding, cx);
                    }))
                    .on_drop::<DragBinding>(cx.listener(|this, dragged: &DragBinding, _, cx| match (dragged.binding, dragged.source) {
                        (Some(binding), DragSource::Slot(_)) => this.write_dropped(Ok(binding), cx),
                        // Key onto key: the two assignments trade places.
                        (Some(_), DragSource::Board(from)) => this.swap_dropped(from, cx),
                        _ => {
                            this.swap_from = None;
                            this.drop_target = None;
                            cx.notify();
                        }
                    })),
            )
            .into_any_element()
    }

    fn legend(&self) -> impl IntoElement {
        let item = |cap: Cap, label: &'static str, dashed: bool| div().flex().items_center().gap(px(6.)).child(swatch(&cap, 26.0, dashed)).child(label);
        let plain = |main: &str| Cap { main: main.into(), ..Cap::default() };
        div()
            .flex()
            .flex_wrap()
            .gap(px(14.))
            .items_center()
            .text_size(px(11.5))
            .text_color(col(DIM))
            .child(item(plain("A"), "通常", false))
            .child(item(Cap { main: "A".into(), sub: Some("⌥".into()), ..Cap::default() }, "上=タップ・下=長押し", false))
            .child(item(Cap { main: "NAV".into(), style: CapStyle::Layer, ..Cap::default() }, "レイヤー", false))
            .child(item(Cap { main: "▽".into(), style: CapStyle::Muted, ..Cap::default() }, "透過", false))
            .child(item(Cap { main: "—".into(), style: CapStyle::Muted, ..Cap::default() }, "なし", false))
            .child(div().flex().items_center().gap(px(6.)).child(div().w(px(9.)).h(px(9.)).rounded_full().bg(col(WARN))).child("適用済み・未保存"))
            .child(item(plain(""), "下書き（未適用）", true))
    }

    /// Choose which keyboard to connect to (no command-line id, or the chip was clicked).
    fn device_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::devices::DeviceState;
        let connected = self.snapshot.is_some() && !self.id.is_empty();
        let scanning = self.devices == DeviceState::Scanning;
        let help = |detail: Option<String>| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(14.))
                .rounded(px(10.))
                .border_1()
                .border_color(col(WARN))
                .bg(col(0xfff8ee))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(col(0x7a3c00)).child("キーボードが見つかりませんでした"))
                .children(crate::devices::HELP.iter().enumerate().map(|(i, t)| div().text_size(px(12.)).text_color(col(0x7a3c00)).child(format!("{}. {t}", i + 1))))
                .when_some(detail, |d, t| d.child(note(format!("詳細: {t}"))))
        };
        let list: AnyElement = match &self.devices {
            DeviceState::Idle => div().into_any_element(),
            DeviceState::Scanning => div().flex().items_center().gap(px(8.)).child(Spinner::new()).child("Bluetooth でキーボードを探しています…").into_any_element(),
            DeviceState::Failed(e) => help(Some(e.clone())).into_any_element(),
            DeviceState::Found(found) if found.is_empty() => help(None).into_any_element(),
            DeviceState::Found(found) => div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(found.iter().enumerate().map(|(i, choice)| {
                    let current = connected && choice.id == self.id;
                    let picked = choice.clone();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .p(px(12.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(col(if current { ACCENT } else { 0xe4e4e8 }))
                        .bg(white())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(14.)).child(choice.name.clone()))
                                .child(note(choice.id.clone())),
                        )
                        .when(current, |d| d.child(Tag::info().child("現在の接続先")))
                        .child(Button::new(("device", i)).primary().label(if current { "再接続" } else { "接続" }).disabled(self.busy.is_some()).on_click(cx.listener(move |this, _, _, cx| this.choose_device(picked.clone(), cx))))
                }))
                .into_any_element(),
        };
        div()
            .mx_auto()
            .mt(px(30.))
            .w(px(560.))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(div().text_size(px(18.)).font_weight(FontWeight::BOLD).child("接続先を選ぶ"))
            .child(note("ZMK Studio に対応したキーボードを Bluetooth で探します。選ぶと接続し、次回から自動で同じキーボードに接続します。").text_size(px(12.)))
            .child(list)
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(Button::new("rescan").label("再検索").disabled(scanning).on_click(cx.listener(|this, _, _, cx| this.scan_devices(cx))))
                    .when(connected, |d| d.child(Button::new("close-picker").label("閉じる").on_click(cx.listener(|this, _, _, cx| {
                        this.choosing = false;
                        cx.notify();
                    })))),
            )
            .into_any_element()
    }

    fn disconnected(&self, reason: &str, cx: &mut Context<Self>) -> AnyElement {
        div()
            .mx_auto()
            .mt(px(40.))
            .max_w(px(460.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .text_center()
            .child(div().w(px(56.)).h(px(56.)).rounded_full().bg(col(0xececf0)).flex().items_center().justify_center().text_size(px(26.)).child("⌨"))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(15.)).child("Toucan に接続していません"))
            .child(note("Mac の Bluetooth 設定でペアリングし、システム設定 › プライバシーとセキュリティ › Bluetooth で端末アプリを許可してください。").text_size(px(12.)))
            .child(note(format!("詳細: {reason}")))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(Button::new("retry").label("再試行").on_click(cx.listener(|this, _, _, cx| this.run(Op::Read, cx))))
                    .child(Button::new("pick-device").label("接続先を選ぶ").on_click(cx.listener(|this, _, _, cx| this.open_device_picker(cx)))),
            )
            .into_any_element()
    }

    fn loading(&self) -> AnyElement {
        use gpui_kit::component::skeleton::Skeleton;
        div()
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children((0..3).map(|_| div().flex().gap(px(8.)).children((0..12).map(|i| div().ml(if i == 6 { px(40.) } else { px(0.) }).child(Skeleton::new().w(px(42.)).h(px(42.)).rounded(px(7.))))))) 
            .into_any_element()
    }

    fn lock_banner(&self, cx: &mut Context<Self>) -> AnyElement {
        // Unlock keys of the current firmware: both outer keys of the top row on each hand (positions 0, 1, 10, 11).
        let cell = |hl: bool, label: &'static str| {
            div()
                .w(px(22.))
                .h(px(22.))
                .rounded(px(4.))
                .border_1()
                .border_color(if hl { col(WARN) } else { col(KEY_BORDER) })
                .bg(if hl { col(WARN) } else { white() })
                .text_color(if hl { white() } else { col(TEXT) })
                .text_size(px(10.))
                .flex()
                .items_center()
                .justify_center()
                .child(label)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(Alert::warning("lock", "最上段の左端2キーと右端2キーを同時に押してから［再読み込み］を押してください。").title("キーボード側で編集が許可されていません"))
            .child(
                div()
                    .flex()
                    .gap(px(3.))
                    .items_center()
                    .child(cell(true, "0"))
                    .child(cell(true, "1"))
                    .children((2..6).map(|_| cell(false, "")))
                    .child(div().w(px(14.)))
                    .children((6..10).map(|_| cell(false, "")))
                    .child(cell(true, "10"))
                    .child(cell(true, "11")),
            )
            .child(div().flex().child(Button::new("relock").label("再読み込み").on_click(cx.listener(|this, _, _, cx| this.run(Op::Read, cx)))))
            .into_any_element()
    }

    fn presets_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let renaming = self.preset_rename.clone();
        let layers = self.snapshot.as_ref().map(|s| s.layer_list());
        let form = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.))
            .child(div().w(px(260.)).child(Input::new(&self.preset_input).cleanable(true)))
            .when(renaming.is_none(), |d| {
                d.child(
                    pill("pl-drafts", "下書きを含める", self.preset_include_drafts, true)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.preset_include_drafts = !this.preset_include_drafts;
                            cx.notify();
                        })),
                )
            })
            .child(
                Button::new("pl-submit")
                    .primary()
                    .label(if renaming.is_some() { "名前を変更" } else { "現在の配置を保存" })
                    .on_click(cx.listener(|this, _, window, cx| this.preset_submit(window, cx))),
            )
            .when(renaming.is_some(), |d| {
                d.child(Button::new("pl-cancel-rename").label("やめる").on_click(cx.listener(|this, _, window, cx| this.preset_cancel_rename(window, cx))))
            });
        let rows = self.presets.iter().enumerate().map(|(i, listed)| {
            let (name, detail, warnings): (String, String, Vec<String>) = match &listed.preset {
                Ok(p) => {
                    let warnings = match (self.snapshot.as_ref(), layers.as_ref()) {
                        (Some(s), Some(l)) => presets::plan_load(p, &s.catalog, l, s.layout().keys.len()).warnings.iter().map(|w| w.text()).collect(),
                        _ => Vec::new(),
                    };
                    (p.name.clone(), format!("保存 {} · {}レイヤー · {}キー · {}", p.saved_at, p.layers.len(), p.key_count, p.layout_name), warnings)
                }
                Err(e) => (listed.file.trim_end_matches(".json").to_string(), "読み込めないファイルです".to_string(), vec![e.clone()]),
            };
            let valid = listed.preset.is_ok();
            let (n1, n2, n3) = (name.clone(), name.clone(), name.clone());
            let shown = warnings.iter().take(3).cloned().collect::<Vec<_>>();
            let more = warnings.len().saturating_sub(3);
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .p(px(12.))
                .rounded(px(10.))
                .border_1()
                .border_color(col(0xe4e4e8))
                .bg(white())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(14.)).child(name))
                        .child(note(detail))
                        .children(shown.into_iter().map(|w| div().text_size(px(11.)).text_color(col(WARN)).child(format!("⚠ {w}"))))
                        .when(more > 0, |d| d.child(div().text_size(px(11.)).text_color(col(WARN)).child(format!("…ほか {more} 件の警告")))),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .flex_shrink_0()
                        .child(Button::new(("pl-load", i)).label("読み込み").disabled(!valid || self.snapshot.is_none()).tooltip("現在の実機と違うキーだけを下書きにします（キーボードへは送りません）").on_click(cx.listener(move |this, _, window, cx| this.preset_load(n1.clone(), window, cx))))
                        .child(Button::new(("pl-rename", i)).label("名前変更").disabled(!valid).on_click(cx.listener(move |this, _, window, cx| this.preset_start_rename(n2.clone(), window, cx))))
                        .child(Button::new(("pl-delete", i)).label("削除").on_click(cx.listener(move |this, _, window, cx| this.preset_confirm_delete(n3.clone(), window, cx)))),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .size_full()
            .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).child("プリセット"))
            .child(note("今のキー配置（全レイヤー）に名前を付けて保存し、あとで下書きとして読み込めます。読み込んだ内容は「適用」「保存」を押すまでキーボードへ送られません。"))
            .child(note(format!("保存先: {}", self.preset_dir.display())))
            .child(form)
            .when_some(self.preset_msg.clone(), |d, (m, err)| d.child(div().text_size(px(12.)).text_color(col(if err { RED } else { GREEN_TEXT })).child(m)))
            .child(
                div()
                    .id("preset-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .when(self.presets.is_empty(), |d| d.child(note("保存済みのプリセットはありません")))
                    .children(rows),
            )
            .into_any_element()
    }

    fn center(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut pane = div().flex_1().min_w_0().h_full().p(px(20.)).px(px(24.)).flex().flex_col().gap(px(14.)).overflow_hidden();
        if self.nav == Nav::Presets {
            return pane.child(self.presets_pane(cx));
        }
        if self.choosing || (self.id.is_empty() && !self.demo) {
            return pane.child(self.device_picker(cx));
        }
        if self.nav != Nav::Keys {
            let body = match self.nav {
                Nav::Combo => self.combos_pane(window, cx),
                Nav::Macro => self.macros_pane(cx),
                _ => self.touchpad_pane(cx),
            };
            return pane.child(body);
        }
        match (&self.conn, self.snapshot.is_some()) {
            (Conn::Disconnected(reason), false) => return pane.child(self.disconnected(reason, cx)),
            (Conn::Loading, false) => return pane.child(self.loading()),
            _ => {}
        }
        if self.conn == Conn::Locked {
            pane = pane.child(self.lock_banner(cx));
        }
        if let Conn::Failed(reason) = &self.conn {
            let time = self.snapshot.as_ref().map(|s| s.loaded_at.clone()).unwrap_or_default();
            pane = pane.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(Alert::error(
                        "fail",
                        format!("通信できませんでした（{reason}）。表示は {time} 時点の内容です。書き込みは止めています。別の Studio クライアントで同時に編集していないか確認してください。"),
                    ))
                    .child(div().flex().child(Button::new("refail").label("再読み込み").on_click(cx.listener(|this, _, _, cx| this.run(Op::Read, cx))))),
            );
        }
        if let Conn::Disconnected(reason) = &self.conn {
            pane = pane.child(Alert::error("gone", format!("接続できませんでした（{reason}）。表示は前回の内容です。")));
        }
        if self.snapshot.is_none() {
            return pane;
        }
        pane.child(self.layer_bar(cx))
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(14.))
                    .child(div().bg(col(0xf7f7f9)).border_1().border_color(col(0xe4e4e8)).rounded(px(12.)).child(self.board(window, cx)))
                    .child(self.legend()),
            )
            .child(self.palette(window, cx))
    }

    /// Updates the hovered key; the tooltip appears after the same delay as other tooltips.
    pub fn set_hover(&mut self, hit: Option<usize>, cx: &mut Context<Self>) {
        if hit == self.hover {
            return;
        }
        self.hover = hit;
        self.hover_shown = None;
        if let Some(index) = hit {
            cx.spawn(async move |view, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                _ = view.update(cx, |this, cx| {
                    if this.hover == Some(index) && this.hover_shown.is_none() {
                        this.hover_shown = Some(index);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub fn drag_over_board(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let hit = self.hit(position);
        if hit != self.drop_target {
            self.drop_target = hit;
            cx.notify();
        }
    }

    fn palette(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(snapshot) = self.snapshot.as_ref() else { return div().into_any_element() };
        let layers = snapshot.layer_list();
        let query = self.palette_search.read(cx).value();
        let dragging = cx.has_active_drag();
        let _ = dragging;

        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(12.)).child("キー一覧"))
            .child(div().w(px(220.)).flex_shrink_0().child(Input::new(&self.palette_search).cleanable(true)))
            .child(note("タイルをキーへドラッグすると下書きに追加されます"))
            .when_some(self.notice.clone(), |d, n| d.child(div().text_size(px(11.)).text_color(col(RED)).child(n)));
        let cats = div()
            .flex()
            .flex_wrap()
            .gap(px(5.))
            .child(pill("pcat-all", "すべて", self.palette_cat.is_none(), true).text_size(px(10.5)).on_click(cx.listener(|this, _, _, cx| {
                this.palette_cat = None;
                cx.notify();
            })))
            .children(Category::FILTERS.iter().map(|&(cat, label)| {
                pill(("pcat", cat as usize), label, self.palette_cat == Some(cat), true).text_size(px(10.5)).on_click(cx.listener(move |this, _, _, cx| {
                    this.palette_cat = Some(cat);
                    cx.notify();
                }))
            }));
        // Virtualized, variable-width tiles. The row packing is cached per (query, category, width), so renders
        // during a drag reuse it instead of re-measuring hundreds of labels.
        let vp = window.viewport_size();
        let panel_w = f32::from(vp.width) - NAV_WIDTH - INSPECTOR_WIDTH - 48.0 - 190.0 - 10.0 - 20.0 - 14.0;
        let width_key = panel_w.max(50.0) as u32;
        let (tiles, rows) = {
            let mut cache = self.palette_cache.borrow_mut();
            let fresh = cache.as_ref().is_some_and(|c| c.query == *query && c.cat == self.palette_cat && c.width == width_key);
            if !fresh {
                let tiles = Rc::new(keys::search(&query, self.palette_cat));
                let layouts: Vec<TileLayout> = tiles.iter().map(|e| layout_tile(&e.cap)).collect();
                let widths: Vec<f32> = layouts.iter().map(|l| l.width).collect();
                let rows = Rc::new(pack_rows(&widths, panel_w.max(50.0), 6.0));
                let layouts = Rc::new(layouts);
                *cache = Some(PaletteCache { query: query.to_string(), cat: self.palette_cat, width: width_key, tiles, rows, layouts });
            }
            let c = cache.as_ref().unwrap();
            (c.tiles.clone(), (c.rows.clone(), c.layouts.clone()))
        };
        let (rows, layouts) = rows;
        let row_count = rows.len();
        let grid = div()
            .flex_1()
            .min_h_0()
            .when(tiles.is_empty(), |d| d.child(note("該当するキーがありません")))
            .when(!tiles.is_empty(), |d| {
                d.child(
                    uniform_list("palette-tiles", row_count, move |range, _, _| {
                        range
                            .map(|r| {
                                div().h(px(50.)).flex().gap(px(6.)).children(rows[r].clone().map(|i| {
                                    let entry = tiles[i];
                                    let cap = Cap { main: entry.cap.clone(), ..Cap::default() };
                                    let mods = entry.usage.modifiers();
                                    let tip = if mods != 0 {
                                        format!("{}\n{}\n{}", entry.ja, entry.zmk, keys::key_name(entry.usage))
                                    } else {
                                        format!("{}\n{}", entry.ja, entry.zmk)
                                    };
                                    div()
                                        .id(("tile", i))
                                        .cursor_grab()
                                        .child(wide_tile(&layouts[i]))
                                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                                        .on_drag(DragKey { usage: entry.usage, cap }, |d, _, _, cx| cx.new(|_| Ghost::new(Some(d.cap.clone()))))
                                }))
                            })
                            .collect::<Vec<_>>()
                    })
                    .size_full(),
                )
            });
        let keys_panel = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(10.))
            .rounded(px(10.))
            .border_1()
            .border_color(col(0xe4e4e8))
            .bg(white())
            .child(header)
            .child(cats)
            .child(grid);

        let slots = self.space.slots.iter().enumerate().map(|(i, binding)| {
            let assignment = decode(&snapshot.catalog, binding);
            let cap = assignment.cap(&layers);
            let tip = assignment.summary(&layers);
            let payload = DragBinding { binding: Some(*binding), cap: cap.clone(), source: DragSource::Slot(i) };
            div()
                .id(("slot", i))
                .relative()
                .cursor_grab()
                .child(swatch(&cap, 44.0, false))
                .child(
                    div()
                        .id(("slot-x", i))
                        .absolute()
                        .top(px(-4.))
                        .right(px(-4.))
                        .w(px(16.))
                        .h(px(16.))
                        .rounded_full()
                        .border_1()
                        .border_color(col(BORDER))
                        .bg(white())
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.))
                        .text_color(col(DIM))
                        .cursor_pointer()
                        .hover(|d| d.bg(col(0xfde7e7)).text_color(col(RED)))
                        .child("×")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.space.remove(i);
                            cx.notify();
                        })),
                )
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_drag(payload, |d, _, _, cx| cx.new(|_| Ghost::new(Some(d.cap.clone()))))
        });
        let space_panel = div()
            .id("space")
            .w(px(190.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(10.))
            .rounded(px(10.))
            .border_1()
            .border_color(col(0xe4e4e8))
            .bg(col(PANEL))
            .drag_over::<DragBinding>(|style, _, _, _| style.bg(col(ACCENT_BG)).border_color(col(ACCENT)))
            .on_drop::<DragBinding>(cx.listener(|this, dragged: &DragBinding, _, cx| {
                if let (Some(binding), DragSource::Board(_)) = (dragged.binding, dragged.source) {
                    this.add_to_space(binding, cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(12.)).child("Space"))
                    .child(Button::new("space-clear").small().label("全消去").disabled(self.space.slots.is_empty()).on_click(cx.listener(|this, _, _, cx| {
                        this.space.clear();
                        cx.notify();
                    }))),
            )
            .child(note("キーをここへドラッグして一時保存。スロットをキーへドラッグすると書き込みます（スロットは残ります）。"))
            .child(
                div()
                    .id("space-slots")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .pt(px(4.))
                            .when(self.space.slots.is_empty(), |d| d.child(note("（空）")))
                            .children(slots),
                    ),
            )
            .child(note("アプリを終了すると消えます"));

        div().flex_1().min_h(px(PALETTE_MIN)).flex().gap(px(10.)).child(keys_panel).child(space_panel).into_any_element()
    }

    // ------------------------------------------------------------ inspector

    fn key_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let list = self.filtered(cx);
        let current = self.draft.as_ref().and_then(Draft::selected_key);
        let cursor = self.cursor.min(list.len().saturating_sub(1));
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(Input::new(&self.search).cleanable(true))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(5.))
                    .child(pill("cat-all", "すべて", self.category.is_none(), true).text_size(px(10.5)).on_click(cx.listener(|this, _, _, cx| {
                        this.category = None;
                        this.cursor = 0;
                        this.cursor_on = false;
                        cx.notify();
                    })))
                    .children(Category::FILTERS.iter().map(|&(cat, label)| {
                        pill(("cat", cat as usize), label, self.category == Some(cat), true).text_size(px(10.5)).on_click(cx.listener(move |this, _, _, cx| {
                            this.category = Some(cat);
                            this.cursor = 0;
                            this.cursor_on = false;
                            cx.notify();
                        }))
                    })),
            )
            .child({
                let view = cx.entity();
                let cursor_on = self.cursor_on;
                let rows = Rc::new(list);
                let count = rows.len();
                div()
                    .h(px(192.))
                    .border_1()
                    .border_color(col(0xd6d6db))
                    .rounded(px(8.))
                    .bg(white())
                    .overflow_hidden()
                    .when(count == 0, |d| d.child(div().p(px(12.)).text_color(col(DIM)).child("該当するキーがありません")))
                    .when(count > 0, |d| {
                        d.child(
                            uniform_list("key-list", count, move |range, _, _| {
                                range
                                    .map(|i| {
                                        let entry = rows[i];
                                        let usage = entry.usage;
                                        let view = view.clone();
                                        div()
                                            .id(("key-row", i))
                                            .h(px(32.))
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .px(px(8.))
                                            .cursor_pointer()
                                            .when(cursor_on && i == cursor, |d| d.bg(col(0xe9e9ef)))
                                            .when(current == Some(usage), |d| d.bg(col(ACCENT_BG)))
                                            .hover(|d| d.bg(col(0xf0f4ff)))
                                            .child(swatch(&Cap { main: entry.cap.clone(), ..Cap::default() }, 24.0, false))
                                            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(entry.ja.clone()))
                                            .child(div().text_size(px(10.5)).text_color(col(DIM)).font_family("Menlo").child(entry.zmk.clone()))
                                            .on_click(move |event: &ClickEvent, window, cx| {
                                                let double = event.click_count() >= 2;
                                                view.update(cx, |this, cx| {
                                                    this.cursor = i;
                                                    this.pick_key(usage, cx);
                                                    if double {
                                                        this.apply(window, cx);
                                                    }
                                                });
                                            })
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .track_scroll(&self.list_scroll)
                            .size_full(),
                        )
                    })
            })
            .child(note("↑↓ で移動 ・ ⏎ で選択 ・ クリックで下書きに反映"))
            .into_any_element()
    }

    fn modifier_row(&self, cx: &mut Context<Self>, single: bool) -> AnyElement {
        let Some(draft) = self.draft.as_ref() else { return div().into_any_element() };
        let (mods, right) = (draft.mods, draft.right);
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .children(MODIFIERS.iter().map(|&(bit, glyph, name)| {
                let on = mods & bit != 0;
                div()
                    .id(("mod", bit as usize))
                    .w(px(52.))
                    .h(px(46.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .border_1()
                    .cursor_pointer()
                    .map(|d| if on { d.bg(col(ACCENT_BG)).border_color(col(ACCENT)).text_color(col(ACCENT)) } else { d.bg(white()).border_color(col(BORDER)) })
                    .child(div().text_size(px(17.)).child(glyph))
                    .child(div().text_size(px(9.)).opacity(0.8).whitespace_nowrap().child(name))
                    .on_click(cx.listener(move |this, _, _, cx| this.edit_draft_with(true, cx, |d| d.toggle_modifier(bit))))
            }))
            .child(
                div()
                    .flex()
                    .ml(px(2.))
                    .flex_shrink_0()
                    .rounded(px(7.))
                    .border_1()
                    .border_color(col(BORDER))
                    .overflow_hidden()
                    .children([("左", false), ("右", true)].map(|(label, is_right)| {
                        div()
                            .id(label)
                            .px(px(12.))
                            .py(px(4.))
                            .cursor_pointer()
                            .when(right == is_right, |d| d.bg(col(ACCENT_BG)).text_color(col(ACCENT)).font_weight(FontWeight::SEMIBOLD))
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| this.edit_draft(cx, |d| d.right = is_right)))
                    })),
            )
            .when(single, |d| d.child(div().w_full().child(note("1つだけ選べます"))))
            .into_any_element()
    }

    fn layer_choices(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(snapshot) = self.snapshot.as_ref() else { return div().into_any_element() };
        let chosen = self.draft.as_ref().and_then(|d| d.layer);
        let own = snapshot.keymap.layers[self.layer].id;
        div()
            .flex()
            .flex_wrap()
            .gap(px(5.))
            .children(snapshot.keymap.layers.iter().map(|layer| {
                let id = layer.id;
                let label = format!("{} {}{}", layer.id, layer.name, if id == own { "（このレイヤー）" } else { "" });
                pill(("layer-choice", id as usize), label, chosen == Some(id), true).on_click(cx.listener(move |this, _, _, cx| this.edit_draft(cx, |d| d.layer = Some(id))))
            }))
            .into_any_element()
    }

    fn radio(&self, id: impl Into<ElementId>, on: bool, enabled: bool, label: impl Into<SharedString>, desc: Option<&'static str>) -> Stateful<Div> {
        div()
            .id(id)
            .flex()
            .items_start()
            .gap(px(8.))
            .px(px(8.))
            .py(px(5.))
            .rounded(px(7.))
            .border_1()
            .cursor_pointer()
            .map(|d| if on { d.bg(col(ACCENT_BG)).border_color(col(ACCENT)) } else { d.bg(white()).border_color(col(BORDER)) })
            .when(!enabled, |d| d.opacity(0.45).cursor_default())
            .child(div().mt(px(3.)).w(px(10.)).h(px(10.)).flex_shrink_0().rounded_full().border_1().border_color(col(if on { ACCENT } else { DIM })).when(on, |d| d.bg(col(ACCENT))))
            .child(div().child(div().child(label.into())).when_some(desc, |d, t| d.child(div().text_size(px(10.5)).text_color(col(DIM)).child(t))))
    }

    fn layer_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(draft) = self.draft.as_ref() else { return div().into_any_element() };
        let catalog = self.catalog().cloned().unwrap_or_default();
        let action = draft.layer_action;
        let base_id = self.snapshot.as_ref().map(|s| s.keymap.layers[0].id);
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(section("動作"))
            .children(LayerAction::ALL.iter().map(|&a| {
                let enabled = catalog.has(a.role());
                self.radio(("lact", a as usize), action == a, enabled, a.label(), None).on_click(cx.listener(move |this, _, _, cx| {
                    if enabled {
                        this.edit_draft(cx, |d| d.layer_action = a);
                    }
                }))
            }))
            .child(section("レイヤー"))
            .child(self.layer_choices(cx))
            .when(action == LayerAction::To && draft.layer.is_some() && draft.layer != base_id, |d| d.child(div().text_size(px(11.)).text_color(col(WARN)).child("戻る手段があるか確認してください")))
            .when(action == LayerAction::Tap, |d| d.child(section("タップ時のキー")).child(self.key_picker(cx)))
            .into_any_element()
    }

    fn special_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(draft) = self.draft.as_ref() else { return div().into_any_element() };
        let catalog = self.catalog().cloned().unwrap_or_default();
        let items = special_items(&catalog);
        let mut group = "";
        let mut out = div().flex().flex_col().gap(px(2.));
        for (i, item) in items.iter().enumerate() {
            if item.group != group {
                group = item.group;
                out = out.child(div().mt(px(4.)).text_size(px(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(col(DIM)).child(group));
            }
            let chosen = match (&draft.special, &item.special) {
                (Some(Special::Fixed(a)), Special::Fixed(b)) => match (a, b) {
                    (Behavior::MouseMove { x, y }, Behavior::MouseMove { x: bx, y: by }) | (Behavior::MouseScroll { x, y }, Behavior::MouseScroll { x: bx, y: by }) => {
                        (x.signum(), y.signum()) == (bx.signum(), by.signum())
                    }
                    _ => a == b,
                },
                (Some(a), b) => a == b,
                _ => false,
            };
            let special = item.special.clone();
            let cap = Cap { main: item.cap.clone(), ..Cap::default() };
            out = out.child(
                div()
                    .id(("special", i))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(chosen, |d| d.bg(col(ACCENT_BG)))
                    .hover(|d| d.bg(col(0xf0f4ff)))
                    .child(swatch(&cap, 26.0, false))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(item.label.clone()))
                    .when(item.danger, |d| d.child(Tag::danger().small().child("注意")))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.edit_draft(cx, |d| {
                            d.special = Some(special.clone());
                            d.kind = Kind::Special;
                        });
                        if event.click_count() >= 2 {
                            this.apply(window, cx);
                        }
                    })),
            );
        }
        let moving = matches!(draft.special, Some(Special::Fixed(Behavior::MouseMove { .. } | Behavior::MouseScroll { .. })));
        let keyed = matches!(draft.special, Some(Special::StickyKey | Special::KeyToggle));
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().id("special-list").max_h(px(230.)).overflow_y_scroll().border_1().border_color(col(0xd6d6db)).rounded(px(8.)).bg(white()).p(px(4.)).child(out))
            .when(moving, |d| d.child(section("移動量・スクロール量（空欄なら既定値）")).child(div().w(px(190.)).child(Input::new(&self.amount))))
            .when(keyed, |d| d.child(section("キー")).child(self.key_picker(cx)))
            .into_any_element()
    }

    fn custom_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(draft) = self.draft.as_ref() else { return div().into_any_element() };
        let Some(catalog) = self.catalog() else { return div().into_any_element() };
        let customs: Vec<_> = catalog.customs().map(|b| (b.id, b.name.clone())).collect();
        let kinds = self.custom_kinds();
        let both_keys = kinds == [ParamKind::Keycode, ParamKind::Keycode];
        let mut out = div().flex().flex_col().gap(px(6.)).child(section("動作")).child(
            div().flex().flex_wrap().gap(px(5.)).children(customs.into_iter().map(|(id, name)| {
                pill(("custom", id as usize), name, draft.custom == Some(id), true).on_click(cx.listener(move |this, _, window, cx| {
                    this.edit_draft(cx, |d| {
                        if d.custom != Some(id) {
                            d.custom = Some(id);
                            d.args = [None; 2];
                            d.slot = Slot::Main;
                        }
                    });
                    this.sync_inputs(window, cx);
                }))
            })),
        );
        let labels = if both_keys { ["長押し", "タップ"] } else { ["引数1", "引数2"] };
        for (position, kind) in kinds.iter().enumerate() {
            let title = labels[position];
            match kind {
                ParamKind::Unused => {}
                ParamKind::Keycode => {
                    let slot = if position == 0 { Slot::Arg1 } else { Slot::Arg2 };
                    let current = draft.args[position].map(zmk_studio_api::HidUsage::from_encoded);
                    out = out.child(
                        div()
                            .id(("arg-key", position))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(8.))
                            .py(px(5.))
                            .rounded(px(7.))
                            .border_1()
                            .cursor_pointer()
                            .map(|d| if draft.slot == slot || (draft.slot == Slot::Main && position == 0) { d.border_color(col(ACCENT)).bg(col(ACCENT_BG)) } else { d.border_color(col(BORDER)).bg(white()) })
                            .child(div().w(px(44.)).text_size(px(11.)).text_color(col(DIM)).child(title))
                            .child(div().child(current.map(keys::key_name).unwrap_or_else(|| "（未選択）".into())))
                            .on_click(cx.listener(move |this, _, _, cx| this.edit_draft(cx, |d| d.slot = slot))),
                    );
                }
                ParamKind::Layer => {
                    out = out.child(section(title)).child(
                        div().flex().flex_wrap().gap(px(5.)).children(self.snapshot.iter().flat_map(|s| s.keymap.layers.iter()).map(|layer| {
                            let id = layer.id;
                            pill(("arg-layer", position * 100 + id as usize), format!("{} {}", layer.id, layer.name), draft.args[position] == Some(id), true)
                                .on_click(cx.listener(move |this, _, _, cx| this.edit_draft(cx, |d| d.args[position] = Some(id))))
                        })),
                    );
                }
                ParamKind::Choices(choices) => {
                    out = out.child(section(title)).child(div().flex().flex_wrap().gap(px(5.)).children(choices.iter().map(|(name, value)| {
                        let value = *value;
                        pill(("arg-choice", position * 1000 + value as usize), name.clone(), draft.args[position] == Some(value), true)
                            .on_click(cx.listener(move |this, _, _, cx| this.edit_draft(cx, |d| d.args[position] = Some(value))))
                    })));
                }
                ParamKind::Range { min, max } => {
                    let (min, max) = (*min, *max);
                    if (max as i64 - min as i64) < 12 {
                        out = out.child(section(title)).child(div().flex().flex_wrap().gap(px(5.)).children((min..=max).map(|v| {
                            let value = v as u32;
                            pill(("arg-range", position * 1000 + v.unsigned_abs() as usize), v.to_string(), draft.args[position] == Some(value), true)
                                .on_click(cx.listener(move |this, _, _, cx| this.edit_draft(cx, |d| d.args[position] = Some(value))))
                        })));
                    } else {
                        out = out.child(section(format!("{title}（{min}〜{max}）").as_str())).child(div().w(px(190.)).child(Input::new(&self.args[position])));
                    }
                }
            }
        }
        out.when(kinds.contains(&ParamKind::Keycode), |d| d.child(section("キー")).child(self.key_picker(cx)))
            .child(note("タイミングなどの動作設定はファームウェア側の定義で、ここでは変えられません。"))
            .into_any_element()
    }

    fn picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(draft) = self.draft.as_ref() else { return div().into_any_element() };
        let catalog = self.catalog().cloned().unwrap_or_default();
        let kind = draft.kind;
        let base_id = self.snapshot.as_ref().map(|s| s.keymap.layers[0].id);
        let own_is_base = self.snapshot.as_ref().is_some_and(|s| Some(s.keymap.layers[self.layer].id) == base_id);
        let panel: AnyElement = match kind {
            Kind::Key => div().flex().flex_col().gap(px(6.)).child(section("キー")).child(self.key_picker(cx)).into_any_element(),
            Kind::Shortcut => div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(section("修飾キー"))
                .child(self.modifier_row(cx, false))
                .child(section("キー"))
                .child(self.key_picker(cx))
                .into_any_element(),
            Kind::ModTap => div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(section("長押しの修飾キー"))
                .child(self.modifier_row(cx, true))
                .child(section("タップのキー"))
                .child(self.key_picker(cx))
                .into_any_element(),
            Kind::Layer => self.layer_panel(cx),
            Kind::Special => self.special_panel(cx),
            Kind::Custom => self.custom_panel(cx),
            Kind::Macro => self.macro_kind_panel(cx),
            Kind::Gesture => self.gesture_kind_panel(cx),
            Kind::Transparency => div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(self.radio("trans", draft.transparent, catalog.has(BehaviorRole::Transparent), "透過 ▽", Some("下のレイヤーの割り当てを使う")).on_click(cx.listener(|this, _, _, cx| this.edit_draft(cx, |d| d.transparent = true))))
                .child(self.radio("none", !draft.transparent, catalog.has(BehaviorRole::None), "なし —", Some("何もしない")).on_click(cx.listener(|this, _, _, cx| this.edit_draft(cx, |d| d.transparent = false))))
                .when(draft.transparent && own_is_base, |d| d.child(div().text_size(px(11.)).text_color(col(WARN)).child("BASE では透過は「なし」と同じ動きになります")))
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(section("割り当てを選ぶ"))
            .child(div().flex().flex_wrap().gap(px(5.)).children(Kind::ALL.iter().filter(|(k, _)| !(*k == Kind::Macro && matches!(self.picker_target, crate::PickerTarget::MacroStep(_)))).map(|&(k, label)| {
                let enabled = k.available(&catalog);
                let mut p = pill(("kind", k as usize), label, kind == k, enabled).on_click(cx.listener(move |this, _, _, cx| this.set_kind(k, cx)));
                if !enabled {
                    p = p.tooltip(|window, cx| Tooltip::new("このキーボードにはこの動作がありません").build(window, cx));
                }
                p
            })))
            .child(panel)
            .into_any_element()
    }

    fn inspector(&self, cx: &mut Context<Self>) -> AnyElement {
        if matches!(self.nav, Nav::Combo | Nav::Macro | Nav::Touchpad) {
            return self.ext_inspector(cx);
        }
        self.key_inspector(cx).into_any_element()
    }

    fn key_inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = div().w(px(INSPECTOR_WIDTH)).flex_shrink_0().h_full().bg(col(PANEL)).flex().flex_col().text_size(px(12.));
        let (Some(snapshot), Some(position)) = (self.snapshot.as_ref(), self.selected) else {
            return shell.child(
                div().m_auto().flex().flex_col().items_center().gap(px(6.)).child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(14.)).child("キーを選択してください")).child(note("キーボード図のキーをクリックすると、割り当てを確認・変更できます。")),
            );
        };
        let layers = snapshot.layer_list();
        let current = self.current().unwrap_or(Assignment::NoKey);
        let description = current.describe(&layers);
        let pending = self.effective().filter(|e| Some(e) != self.current().as_ref());
        let incomplete = self.picker_target == crate::PickerTarget::Key && self.draft.as_ref().zip(self.catalog()).is_some_and(|(d, c)| d.assignment(c).is_none());
        let staged = self.layer_id().is_some_and(|l| self.staged_binding(l, position).is_some());
        let key_count = snapshot.layout().keys.len();
        let rows = div().flex().flex_col().gap(px(1.)).children(
            [("種別".to_string(), description.kind.clone()), ("動作".to_string(), description.behavior.clone())]
                .into_iter()
                .chain(description.params.iter().cloned())
                .map(|(k, v)| div().flex().gap(px(8.)).child(div().w(px(48.)).flex_shrink_0().text_color(col(DIM)).child(k)).child(div().flex_1().min_w_0().child(v))),
        );
        let footer = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(12.))
            .bg(col(PANEL))
            .border_t_1()
            .border_color(col(0xe4e4e8))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .p(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(col(0xd6d6db))
                    .bg(col(0xf4f4f7))
                    .child(swatch(&current.cap(&layers), 34.0, false))
                    .child("→")
                    .child(match &pending {
                        Some(a) => swatch(&a.cap(&layers), 34.0, true),
                        None => swatch(&Cap { main: "".into(), ..Cap::default() }, 34.0, true).opacity(0.5),
                    })
                    .child(div().flex_1().min_w_0().text_size(px(11.5)).child(pending.as_ref().map(|a| a.summary(&layers)).unwrap_or_else(|| "変更なし".into()))),
            )
            .when(incomplete, |d| d.child(note("必要な項目を選ぶと、すぐ下書きに反映されます")))
            .when_some(self.notice.clone(), |d, n| d.child(div().text_size(px(11.)).text_color(col(RED)).child(n)))
            .child(note(if self.demo { "デモ表示: 下書きは作れますが、キーボードへは適用できません。" } else { "選ぶとすぐ下書きに入ります（⌘Z で戻せます）。ツールバーの「適用」でキーボードへ送り、「保存」で残します。" }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(Button::new("cancel").label("この下書きを取り消す").tooltip("このキーをキーボードの値に戻します（⌘Z で元に戻せます）").disabled(!staged).on_click(cx.listener(|this, _, _, cx| this.discard_key_draft(cx)))),
            );
        shell
            .child(
                div()
                    .id("inspector-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .flex_wrap()
                            .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).child(format!("キー {}", position + 1)))
                            .when_some(position_description(position, key_count), |d, t| d.child(div().text_color(col(DIM)).child(t)))
                            .child(div().px(px(7.)).rounded(px(6.)).border_1().border_color(col(PURPLE_BORDER)).bg(col(PURPLE_BG)).text_color(col(PURPLE)).text_size(px(11.)).child(layers.get(self.layer).map(|(_, n)| n.clone()).unwrap_or_default()))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .justify_end()
                                    .gap(px(6.))
                                    .child(Button::new("copy").small().label("コピー").tooltip("⌘C").on_click(cx.listener(|this, _, _, cx| this.copy(cx))))
                                    .child(Button::new("paste").small().label("貼り付け").tooltip("⌘V（下書きに追加）").disabled(self.copied.is_none()).on_click(cx.listener(|this, _, _, cx| this.paste(cx)))),
                            ),
                    )
                    .child(section("現在の割り当て"))
                    .child(rows)
                    .child(self.picker(cx)),
            )
            .child(footer)
    }

    // ------------------------------------------------------------ status bar

    fn status_bar(&self, dragging: bool) -> impl IntoElement {
        let target = self.hover.or(self.selected);
        let swap = if dragging { self.swap_from.zip(self.drop_target).filter(|(a, b)| a != b) } else { None };
        let text = match (self.snapshot.as_ref(), target) {
            (Some(s), _) if swap.is_some() => {
                let (a, b) = swap.unwrap_or_default();
                let layers = s.layer_list();
                let name = |p: usize| {
                    let main = self.layer_id().and_then(|l| self.staged_binding(l, p)).map(|b| decode(&s.catalog, &b)).or_else(|| s.assignment(self.layer, p)).map(|x| x.cap(&layers).main).unwrap_or_default();
                    format!("キー {} {}", p + 1, main)
                };
                format!("{} ⇄ {} を入れ替え", name(a), name(b))
            }
            (Some(s), Some(p)) => s.assignment(self.layer, p).map(|a| format!("キー {}: {}", p + 1, a.summary(&s.layer_list()))).unwrap_or_default(),
            _ => String::new(),
        };
        let lock = self.state_label();
        let loaded = self.snapshot.as_ref().map(|s| format!("{} に読み込み", s.loaded_at)).unwrap_or_default();
        div()
            .flex_shrink_0()
            .h(px(28.))
            .px(px(16.))
            .flex()
            .items_center()
            .justify_between()
            .bg(col(BAR))
            .text_size(px(11.))
            .text_color(col(DIM))
            .child(div().w(px(260.)).child(format!("Toucan · Bluetooth · {lock}")))
            .child(loaded)
            .child(div().w(px(420.)).text_right().overflow_hidden().whitespace_nowrap().child(text))
    }
}

/// Optional frame statistics (`TOUCAN_PERF=1`): renders per second during a drag, mean time between renders,
/// and mean time spent building the element tree.
#[derive(Default)]
pub struct Perf {
    last: Option<std::time::Instant>,
    window: Option<std::time::Instant>,
    renders: u32,
    since_last: f64,
    build: f64,
}

impl Perf {
    fn record(&mut self, started: std::time::Instant, dragging: bool) {
        let now = std::time::Instant::now();
        if dragging {
            if let Some(last) = self.last {
                self.since_last += (started - last).as_secs_f64() * 1000.0;
            }
            self.renders += 1;
            self.build += (now - started).as_secs_f64() * 1000.0;
            let window = *self.window.get_or_insert(started);
            if (now - window).as_secs_f64() >= 1.0 {
                eprintln!(
                    "perf: drag renders={} mean_gap={:.1}ms mean_build={:.2}ms",
                    self.renders,
                    self.since_last / self.renders as f64,
                    self.build / self.renders as f64
                );
                *self = Self::default();
            }
        } else {
            self.window = None;
            self.renders = 0;
            self.since_last = 0.0;
            self.build = 0.0;
        }
        self.last = Some(started);
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let started = std::time::Instant::now();
        if self.nav == Nav::Touchpad {
            self.ensure_pointer_controls(window, cx);
            self.ensure_gesture_controls(window, cx);
        }
        let tree = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(white())
            .text_color(col(TEXT))
            .text_size(px(13.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.on_key(event, window, cx)))
            .child(self.title_bar(window, cx))
            .child(div().flex_1().min_h_0().flex().child(self.nav_pane(cx)).child(self.center(window, cx)).child(self.inspector(cx)))
            .child(self.status_bar(cx.has_active_drag()));
        if self.perf_on {
            self.perf.borrow_mut().record(started, cx.has_active_drag());
        }
        tree
    }
}

#[cfg(test)]
mod ghost_tests {
    use super::{GHOST_SIZE, ghost_shift};
    use gpui_kit::{point, px};

    #[test]
    fn the_preview_is_moved_so_its_centre_sits_under_the_pointer() {
        // Grabbed at (300, 200) with the board's corner at (100, 80): GPUI's offset is (200, 120). The preview's corner
        // would land at pointer − (200, 120); after the shift it is at pointer − (22, 22): centred.
        let (dx, dy) = ghost_shift(point(px(200.), px(120.)));
        assert_eq!((200.0 - dx, 120.0 - dy), (GHOST_SIZE / 2.0, GHOST_SIZE / 2.0));
        // Grabbing the very corner of the origin element needs no correction beyond centring.
        assert_eq!(ghost_shift(point(px(0.), px(0.))), (-22.0, -22.0));
    }
}
