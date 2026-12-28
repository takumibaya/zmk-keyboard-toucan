//! The frame around every screen: toolbar, navigation, layer pills, notices and the status bar.

use super::*;
use crate::changes::{nav_of, screen_of};
use crate::ext_model::{ChangeEntry, ChangeId, Ext, Screen};
use crate::rpc::{FEATURE_COMBO, FEATURE_GESTURE, FEATURE_MACRO, FEATURE_POINTER};
use gpui_kit::component::popover::Popover;

pub const NAV_WIDTH: f32 = 176.0;

const NAV: [[(Nav, &str, u32); 3]; 2] = [
    [
        (Nav::Keys, "キー割り当て", 0),
        (Nav::Combo, "同時押し", FEATURE_COMBO),
        (Nav::Macro, "マクロ", FEATURE_MACRO),
    ],
    [
        (Nav::Gesture, "ジェスチャー", FEATURE_GESTURE),
        (Nav::Cursor, "カーソル", FEATURE_POINTER),
        (Nav::Presets, "プリセット", 0),
    ],
];

fn dot(hex: u32) -> Div {
    div()
        .size(px(8.))
        .flex_shrink_0()
        .rounded_full()
        .bg(col(hex))
}

impl Editor {
    fn connection_text(&self) -> (u32, String) {
        let p = pal();
        let name = if self.device_name.is_empty() {
            "Toucan"
        } else {
            &self.device_name
        };
        if let Some(busy) = self.busy {
            return (
                p.accent,
                if busy == Busy::Reading {
                    "読み込み中…".into()
                } else {
                    "通信中…".into()
                },
            );
        }
        if self.demo {
            return (p.accent, "デモ".into());
        }
        if self.id.is_empty() {
            return (p.strong, "接続先を選んでください".into());
        }
        match self.conn {
            Conn::Loading => (p.accent, "読み込み中…".into()),
            Conn::Disconnected(_) => (p.strong, "未接続".into()),
            Conn::Locked => (p.trial, "ロック中".into()),
            Conn::Failed(_) => (p.danger, "通信エラー".into()),
            Conn::Ready => (0x28c840, format!("{name} ・ 接続中")),
        }
    }

    /// The connection chip; clicking it shows the target and lets it be re-read or changed.
    fn connection(&self, cx: &mut Context<Self>) -> Popover {
        let (color, text) = self.connection_text();
        let view = cx.entity();
        Popover::new("connection")
            .trigger(
                Button::new("chip").small().rounded(px(999.)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(dot(color))
                        .child(format!("{text} ⌄")),
                ),
            )
            .content(move |_, _, cx| {
                let editor = view.read(cx);
                let (name, id) = if editor.demo {
                    ("デモデータ".to_string(), "—".to_string())
                } else {
                    (editor.device_name.clone(), editor.id.clone())
                };
                let loaded = editor
                    .snapshot
                    .as_ref()
                    .map_or("—".to_string(), |s| s.loaded_at.clone());
                let (busy, demo) = (editor.busy.is_some(), editor.demo);
                let (reload, change) = (view.clone(), view.clone());
                div()
                    .w(px(300.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .child(if name.is_empty() {
                                "Toucan".to_string()
                            } else {
                                name
                            }),
                    )
                    .child(note(format!("ID: {id}")))
                    .child(note(format!("最終読み込み: {loaded}")))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                Button::new("reload")
                                    .small()
                                    .label("読み直す")
                                    .disabled(busy || demo)
                                    .on_click(move |_, _, cx| {
                                        reload.update(cx, |this, cx| this.run(Op::Read, cx))
                                    }),
                            )
                            .child(
                                Button::new("change-device")
                                    .small()
                                    .label("接続先を変える")
                                    .disabled(demo)
                                    .on_click(move |_, _, cx| {
                                        change.update(cx, |this, cx| this.open_device_picker(cx))
                                    }),
                            ),
                    )
            })
    }

    /// The state tag: how many settings are drafts / only tried. Clicking it lists the changes.
    fn state_tag(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = pal();
        let drafts = self.draft_count();
        let trial = self.has_trial();
        if drafts == 0 && !trial {
            return self.snapshot.is_some().then(|| {
                div()
                    .text_size(px(12.))
                    .text_color(col(p.dim))
                    .child("✓ 保存済み")
                    .into_any_element()
            });
        }
        let trial_text = self
            .trial_count()
            .map_or("お試し中".to_string(), |n| format!("お試し中 {n}"));
        let tag = |text: String, fg: u32, bg: u32, border: u32| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(24.))
                .px(px(10.))
                .rounded_full()
                .border_1()
                .border_color(col(border))
                .bg(col(bg))
                .text_color(col(fg))
                .text_size(px(12.))
                .child(text)
        };
        let face = div()
            .flex()
            .gap(px(6.))
            .when(drafts > 0, |d| {
                d.child(
                    tag(
                        format!("下書き {drafts}"),
                        p.accent_text,
                        p.accent_soft,
                        p.accent_text,
                    )
                    .border_dashed(),
                )
            })
            .when(trial, |d| {
                d.child(tag(trial_text, p.trial_text, p.trial_soft, p.trial_border))
            });
        let view = cx.entity();
        let tip = if drafts > 0 {
            "まだキーボードに送っていません"
        } else {
            "キーボードで使えます。保存しないと、再起動で元に戻ります"
        };
        Some(
            Popover::new("changes")
                .open(self.changes_open)
                .on_open_change(cx.listener(|this, open: &bool, _, cx| {
                    this.changes_open = *open;
                    cx.notify();
                }))
                .trigger(
                    Button::new("state")
                        .small()
                        .ghost()
                        .tooltip(tip)
                        .child(face),
                )
                .content(move |_, _, cx| changes_list(&view, cx))
                .into_any_element(),
        )
    }

    fn revert_menu(&self, cx: &mut Context<Self>) -> Popover {
        let drafts = self.draft_count();
        let trial = self.has_trial();
        let view = cx.entity();
        Popover::new("revert")
            .trigger(Button::new("revert-button").small().label("戻す ⌄").disabled(drafts == 0 && !trial))
            .content(move |_, _, cx| {
                let editor = view.read(cx);
                let screen = screen_of(editor.nav);
                let here = screen.is_some_and(|s| editor.changes().iter().any(|c| c.screen == s));
                let can_restore = editor.writable() && editor.has_trial();
                let popover = cx.entity();
                let item = |id: &'static str, label: &'static str, enabled: bool, act: Rc<dyn Fn(&mut Editor, &mut Window, &mut Context<Editor>)>| {
                    let (view, popover) = (view.clone(), popover.clone());
                    Button::new(id).small().ghost().label(label).disabled(!enabled).on_click(move |_, window, cx| {
                        popover.update(cx, |s, cx| s.dismiss(window, cx));
                        view.update(cx, |this, cx| act(this, window, cx));
                    })
                };
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(4.))
                    .child(item("revert-screen", "この画面の下書きを消す", here, Rc::new(move |this, _, cx| {
                        if let Some(s) = screen {
                            this.discard_screen_drafts(s, cx);
                        }
                    })))
                    .child(item("revert-all", "すべての下書きを消す", drafts > 0, Rc::new(|this, _, cx| this.discard_all_drafts(cx))))
                    .child(item("revert-saved", "保存した状態に戻す…", can_restore, Rc::new(|this, window, cx| this.confirm_discard(window, cx))))
            })
    }

    pub(super) fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let drafts = self.draft_count();
        let can = self.writable();
        let error = self.input_error();
        let demo_tip = self.demo.then_some("デモでは送れません");
        let try_tip = demo_tip
            .map(str::to_string)
            .or_else(|| error.clone())
            .unwrap_or_else(|| "下書きをキーボードへ送ります（⌘⏎）".into());
        let save_tip = demo_tip.unwrap_or("下書きを送ってから保存します（⌘S）");
        let read_only = self.snapshot.is_some() && self.conn != Conn::Ready && !self.demo;
        TitleBar::new()
            .h(px(40.))
            .border_0()
            .bg(col(pal().bar))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pr(px(12.))
                    .child(
                        div()
                            .mr(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Toucan Studio"),
                    )
                    .child(self.connection(cx))
                    .child(div().flex_1())
                    .children(self.state_tag(cx))
                    .when(read_only, |d| {
                        d.child(Tag::secondary().child("読み取り専用"))
                    })
                    .child(self.revert_menu(cx))
                    .child(
                        Button::new("try")
                            .small()
                            .label("キーボードで試す")
                            .tooltip(try_tip)
                            .disabled(drafts == 0 || !can || error.is_some())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.try_on_keyboard(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("save")
                            .small()
                            .primary()
                            .label("保存")
                            .tooltip(save_tip)
                            .disabled(!(can && (drafts > 0 || self.has_trial())) || error.is_some())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.confirm_save(window, cx)),
                            ),
                    ),
            )
    }

    pub(super) fn nav_pane(&self, cx: &mut Context<Self>) -> Div {
        let p = pal();
        let unsupported = matches!(self.ext, Ext::Unsupported(_));
        div()
            .w(px(NAV_WIDTH))
            .flex_shrink_0()
            .h_full()
            .bg(col(p.bar))
            .px(px(10.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .children([&NAV[0][..], &NAV[1][..2], &NAV[1][2..]].map(|group| {
                div()
                    .flex()
                    .flex_col()
                    .children(group.iter().map(|&(nav, label, feature)| {
                        let on = self.nav == nav;
                        let missing = feature != 0
                            && (unsupported || self.ext.data().is_some_and(|d| !d.has(feature)));
                        let (draft, trial) =
                            screen_of(nav).map_or((false, false), |s| self.screen_state(s));
                        div()
                            .id(label)
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(32.))
                            .px(px(10.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .tab_index(0)
                            .focus_visible(|s| s.bg(col(p.accent_soft)))
                            .when(on, |d| {
                                d.bg(col(p.accent_soft))
                                    .text_color(col(p.accent_text))
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!on && missing, |d| d.text_color(col(p.dim)))
                            .child(label)
                            .when(missing, |d| {
                                d.child(Tag::secondary().small().child("未対応"))
                            })
                            .children(state_mark(draft, trial))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.show_screen(nav, window, cx)
                            }))
                    }))
            }))
    }

    pub fn show_screen(&mut self, nav: Nav, window: &mut Window, cx: &mut Context<Self>) {
        self.nav = nav;
        self.chooser = None;
        self.ext_msg = None;
        if self.picker_target != crate::PickerTarget::Key {
            self.cancel_draft(window, cx);
        }
        if nav == Nav::Presets {
            self.refresh_presets();
        }
        // Keys can switch the gestures on and off, so the screen re-reads them when the link is free.
        if nav == Nav::Gesture
            && self.writable()
            && self.ext.data().is_some_and(|d| d.gesture_info().is_some())
        {
            self.ext_run(crate::ext_model::ExtOp::RefreshGesture, cx);
        }
        cx.notify();
    }

    /// The layer pills, wrapped so that every layer is visible.
    pub(super) fn layer_bar(&self, legend: bool, cx: &mut Context<Self>) -> Div {
        let p = pal();
        let Some(snapshot) = self.snapshot.as_ref() else {
            return div();
        };
        let pills = snapshot.keymap.layers.iter().enumerate().map(|(i, layer)| {
            let on = i == self.layer;
            div()
                .id(("layer", i))
                .flex()
                .items_center()
                .gap(px(5.))
                .h(px(26.))
                .px(px(12.))
                .rounded_full()
                .border_1()
                .border_color(col(if on { p.accent } else { p.control }))
                .bg(col(if on { p.accent } else { p.window }))
                .text_size(px(12.))
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(|s| s.border_color(col(p.accent)))
                .when(on, |d| {
                    d.text_color(white()).font_weight(FontWeight::SEMIBOLD)
                })
                .child(div().text_size(px(11.)).opacity(0.75).child(i.to_string()))
                .child(layer.name.clone())
                .tooltip(|window, cx| Tooltip::new("⌘0–⌘9 で切り替え").build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.chooser = None;
                    this.set_layer(i, window, cx)
                }))
        });
        let view = cx.entity();
        div()
            .flex_shrink_0()
            .flex()
            .items_start()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(pills),
            )
            .when(legend, |d| {
                d.child(
                    Popover::new("legend")
                        .anchor(Anchor::TopRight)
                        .trigger(Button::new("legend-button").small().label("見かた"))
                        .content(move |_, _, cx| view.read(cx).legend()),
                )
            })
    }

    /// The notice above every screen for a lost or restricted connection.
    pub(super) fn state_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = pal();
        let time = self
            .snapshot
            .as_ref()
            .map(|s| s.loaded_at.clone())
            .unwrap_or_default();
        let banner = |title: &'static str, body: String| {
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(8.))
                .p(px(12.))
                .rounded(px(10.))
                .border_1()
                .border_color(col(p.trial_border))
                .bg(col(p.trial_soft))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(body)
        };
        match &self.conn {
            _ if self.demo => None,
            Conn::Disconnected(_) if self.snapshot.is_some() => Some(
                banner(
                    "接続が切れました",
                    format!("表示は {time} 時点の内容です。下書きは残っています。"),
                )
                .child(
                    Button::new("reconnect")
                        .small()
                        .label("つなぎ直す")
                        .on_click(cx.listener(|this, _, _, cx| this.run(Op::Read, cx))),
                ),
            ),
            Conn::Locked => Some(
                banner(
                    "キーボード側で編集が許可されていません",
                    "最上段の左端2つと右端2つを同時に押してください。".into(),
                )
                .child(unlock_keys())
                .child(
                    Button::new("relock")
                        .small()
                        .label("読み直す")
                        .on_click(cx.listener(|this, _, _, cx| this.run(Op::Read, cx))),
                ),
            ),
            Conn::Failed(reason) => Some(
                banner("キーボードと通信できませんでした", reason.clone()).child(
                    Button::new("refail")
                        .small()
                        .label("読み直す")
                        .on_click(cx.listener(|this, _, _, cx| this.run(Op::Read, cx))),
                ),
            ),
            _ => None,
        }
    }

    pub(super) fn status_bar(&self, dragging: bool) -> Div {
        let target = self
            .hover
            .or(self.selected.filter(|&p| !self.is_gesture_position(p)));
        let swap = if dragging {
            self.swap_from.zip(self.drop_target).filter(|(a, b)| a != b)
        } else {
            None
        };
        let text = match (self.snapshot.as_ref(), target) {
            _ if self.nav == Nav::Gesture => self.gesture_status(),
            (Some(s), _) if swap.is_some() => {
                let (a, b) = swap.unwrap_or_default();
                let layers = s.layer_list();
                let name = |p: usize| {
                    let main = self
                        .layer_id()
                        .and_then(|l| self.staged_binding(l, p))
                        .map(|b| decode(&s.catalog, &b))
                        .or_else(|| s.assignment(self.layer, p))
                        .map(|x| x.cap(&layers).main)
                        .unwrap_or_default();
                    format!("キー {} {}", p + 1, main)
                };
                format!("{} ⇄ {} を入れ替え", name(a), name(b))
            }
            (Some(s), Some(p)) if self.nav == Nav::Keys => s
                .assignment(self.layer, p)
                .map(|a| format!("キー {}: {}", p + 1, a.summary(&s.layer_list())))
                .unwrap_or_default(),
            _ => String::new(),
        };
        let loaded = self
            .snapshot
            .as_ref()
            .map(|s| format!("{} に読み込み", s.loaded_at))
            .unwrap_or_default();
        div()
            .flex_shrink_0()
            .h(px(28.))
            .px(px(12.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .bg(col(pal().bar))
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(col(pal().dim))
            .child(div().min_w_0().truncate().child(text))
            .child(div().flex_shrink_0().child(loaded))
    }
}

/// The unlock keys of the current firmware: the two outer keys of the top row on each hand.
fn unlock_keys() -> Div {
    let p = pal();
    let cell = |hl: bool| {
        div()
            .size(px(18.))
            .rounded(px(4.))
            .border_1()
            .border_color(col(if hl { p.trial } else { p.control }))
            .bg(col(if hl { p.trial } else { p.window }))
    };
    div()
        .flex()
        .gap(px(3.))
        .children((0..12).map(|i| cell(!(2..10).contains(&i)).when(i == 6, |d| d.ml(px(14.)))))
}

/// The changes popover: grouped by screen, each row leads to its setting and can be undone alone.
fn changes_list<T: 'static>(view: &Entity<Editor>, cx: &mut Context<T>) -> AnyElement {
    let p = pal();
    let editor = view.read(cx);
    let entries: Vec<ChangeEntry> = editor.changes();
    let trial: Vec<Screen> = Screen::ALL
        .into_iter()
        .filter(|s| editor.screen_state(*s).1)
        .collect();
    let writable = editor.writable();
    let groups = Screen::ALL.into_iter().filter_map(|screen| {
        let rows: Vec<ChangeEntry> = entries
            .iter()
            .filter(|e| e.screen == screen)
            .cloned()
            .collect();
        let tried = trial.contains(&screen);
        if rows.is_empty() && !tried {
            return None;
        }
        let feature = match screen {
            Screen::Keys => None,
            Screen::Combo => Some(FEATURE_COMBO),
            Screen::Macro => Some(FEATURE_MACRO),
            Screen::Gesture => Some(FEATURE_GESTURE),
            Screen::Cursor => Some(FEATURE_POINTER),
        };
        let lines = rows.into_iter().enumerate().map(|(i, entry)| {
            let (go, undo) = (view.clone(), view.clone());
            let (id, undo_id) = (entry.id.clone(), entry.id.clone());
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(state_mark(true, false).unwrap_or_else(div))
                .child(
                    div()
                        .id((screen.label(), i))
                        .flex_1()
                        .min_w_0()
                        .cursor_pointer()
                        .child(entry.text())
                        .on_click(move |_, window, cx| {
                            go.update(cx, |this, cx| this.go_to_change(screen, &id, window, cx))
                        }),
                )
                .child(
                    Button::new((screen.label(), 1000 + i))
                        .small()
                        .ghost()
                        .label("↺")
                        .tooltip("この変更を戻す")
                        .on_click(move |_, _, cx| {
                            undo.update(cx, |this, cx| this.remove_change(&undo_id, cx))
                        }),
                )
        });
        let (save, restore) = (view.clone(), view.clone());
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(screen.label()),
                )
                .children(lines)
                .when(tried, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .children(state_mark(false, true))
                            .child("お試し中の変更があります"),
                    )
                })
                .when_some(feature.filter(|_| tried), |d, feature| {
                    d.child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                Button::new(("save-screen", feature as usize))
                                    .small()
                                    .label("この画面だけ保存")
                                    .disabled(!writable)
                                    .on_click(move |_, window, cx| {
                                        save.update(cx, |this, cx| {
                                            this.ext_confirm_feature(feature, true, window, cx)
                                        })
                                    }),
                            )
                            .child(
                                Button::new(("restore-screen", feature as usize))
                                    .small()
                                    .label("この画面だけ戻す")
                                    .disabled(!writable)
                                    .on_click(move |_, window, cx| {
                                        restore.update(cx, |this, cx| {
                                            this.ext_confirm_feature(feature, false, window, cx)
                                        })
                                    }),
                            ),
                    )
                }),
        )
    });
    div()
        .id("changes-list")
        .w(px(420.))
        .max_h(px(460.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(12.))
        .text_size(px(12.))
        .text_color(col(p.text))
        .children(groups)
        .into_any_element()
}

impl Editor {
    /// A row of the changes list: opens the screen and selects the setting.
    fn go_to_change(
        &mut self,
        screen: Screen,
        id: &ChangeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.changes_open = false;
        self.show_screen(nav_of(screen), window, cx);
        match *id {
            ChangeId::Key { layer_id, position } => {
                if let Some(layer) = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.keymap.layers.iter().position(|l| l.id == layer_id))
                {
                    self.set_layer(layer, window, cx);
                }
                match self
                    .ext
                    .data()
                    .and_then(|d| d.gesture_info())
                    .and_then(|i| crate::ext_model::gesture_slot_at(i, position))
                {
                    Some(slot) => self.select_gesture(slot.item, slot.dir, cx),
                    None => self.select(Some(position), window, cx),
                }
            }
            ChangeId::Gesture(change) => {
                if let Some(item) = gesture::item_of(change) {
                    self.select_gesture(item, None, cx);
                }
            }
            ChangeId::Combo(_) | ChangeId::Macro(_) | ChangeId::Cursor(_) => {}
        }
        cx.notify();
    }
}
