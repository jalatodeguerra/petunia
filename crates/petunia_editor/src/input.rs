//! The central input router.
//!
//! One function decides where an input event goes: to egui (a text field has
//! focus), to the modal operator that is running, or to the viewport / global
//! hotkeys. It is pure (no egui or Bevy types) so the arbitration rules are
//! unit-tested. The Bevy glue translates egui events into [`InputEvent`]s and
//! feeds every one through [`InputRouter::route`].
//!
//! Rules, in order:
//! 1. Keyboard input while a text field has focus is swallowed (no hotkeys).
//! 2. While a modal operator runs, keys only reach the operator (digits, `.`,
//!    `-`, Backspace, X/Y, Enter, Esc). All other hotkeys, undo included, are
//!    blocked. Left click confirms and right click cancels wherever the
//!    pointer is.
//! 3. Otherwise Ctrl shortcuts (undo/redo/save) and the transport keys (Space,
//!    arrows) work anywhere; single-key hotkeys (G R S A Alt+A I Alt+I
//!    Shift+I Home) and pointer actions need the pointer to be over the viewport.

use glam::Vec2;

use crate::modal::{Axis, Op};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    /// Ctrl (Command on macOS).
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A letter, lower case.
    Char(char),
    Enter,
    Escape,
    Backspace,
    Delete,
    Home,
    Space,
    Left,
    Right,
    Up,
    Down,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputEvent {
    /// Key press (not release).
    Key {
        key: Key,
        mods: Mods,
    },
    /// Typed text character (after layout, used for numeric entry).
    Text(char),
    PointerMoved(Vec2),
    Button {
        button: Button,
        pressed: bool,
        pos: Vec2,
        mods: Mods,
    },
    /// Wheel notches, positive = zoom in.
    Wheel {
        amount: f32,
        pos: Vec2,
    },
    /// The pointer left the window (button releases will not be seen).
    PointerGone,
    /// The window lost focus.
    FocusLost,
}

/// What the UI layer knows about this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct RouterCtx {
    /// A text field (or other egui widget) wants keyboard input.
    pub text_focus: bool,
    /// The pointer is over the viewport tab and not covered by another widget.
    pub pointer_in_viewport: bool,
    /// The operator that is running, if any.
    pub modal: Option<Op>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Undo,
    Redo,
    Save,
    SaveAs,
    SelectAll,
    DeselectAll,
    FrameAll,
    StartModal(Op),
    /// Space: play or pause.
    TogglePlay,
    /// Left / Right arrow: step the playhead by whole frames.
    StepFrame(i32),
    /// Shift+Left / Shift+Right: first or last frame.
    JumpStart,
    JumpEnd,
    /// Down / Up arrow: previous or next key.
    JumpKey(i32),
    /// I: insert keys for the selected bones at the playhead.
    InsertKey,
    /// Alt+I: delete the selected bones' keys at the playhead.
    DeleteKey,
    /// Shift+I: add an IK constraint from the selection.
    AddIk,
    ModalAxis(Axis),
    ModalChar(char),
    ModalBackspace,
    ModalConfirm,
    ModalCancel,
    /// Cursor moved while a modal operator runs (screen position).
    ModalCursor(Vec2),
    Click {
        pos: Vec2,
        shift: bool,
    },
    Pan(Vec2),
    Zoom {
        amount: f32,
        pos: Vec2,
    },
}

#[derive(Debug, Default)]
pub struct InputRouter {
    panning: bool,
    last_pos: Option<Vec2>,
}

impl InputRouter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Decide what `ev` does. `None` means it is not for us (egui keeps it).
    pub fn route(&mut self, ev: &InputEvent, ctx: &RouterCtx) -> Option<Action> {
        match *ev {
            InputEvent::Key { key, mods } => {
                if ctx.text_focus {
                    return None;
                }
                if ctx.modal.is_some() {
                    return match key {
                        Key::Escape => Some(Action::ModalCancel),
                        Key::Enter => Some(Action::ModalConfirm),
                        Key::Backspace => Some(Action::ModalBackspace),
                        Key::Char('x') if !mods.ctrl && !mods.alt => {
                            Some(Action::ModalAxis(Axis::X))
                        }
                        Key::Char('y') if !mods.ctrl && !mods.alt => {
                            Some(Action::ModalAxis(Axis::Y))
                        }
                        _ => None,
                    };
                }
                if mods.ctrl {
                    return match key {
                        Key::Char('z') if mods.shift => Some(Action::Redo),
                        Key::Char('z') => Some(Action::Undo),
                        Key::Char('y') => Some(Action::Redo),
                        Key::Char('s') if mods.shift => Some(Action::SaveAs),
                        Key::Char('s') => Some(Action::Save),
                        _ => None,
                    };
                }
                // Transport keys work wherever the pointer is (not while typing).
                match key {
                    Key::Space => return Some(Action::TogglePlay),
                    Key::Left if mods.shift => return Some(Action::JumpStart),
                    Key::Right if mods.shift => return Some(Action::JumpEnd),
                    Key::Left => return Some(Action::StepFrame(-1)),
                    Key::Right => return Some(Action::StepFrame(1)),
                    Key::Down => return Some(Action::JumpKey(-1)),
                    Key::Up => return Some(Action::JumpKey(1)),
                    _ => {}
                }
                if !ctx.pointer_in_viewport {
                    return None;
                }
                match key {
                    Key::Char('i') if mods.alt => Some(Action::DeleteKey),
                    Key::Char('i') if mods.shift => Some(Action::AddIk),
                    Key::Char('i') => Some(Action::InsertKey),
                    Key::Char('g') if !mods.alt => Some(Action::StartModal(Op::Grab)),
                    Key::Char('r') if !mods.alt => Some(Action::StartModal(Op::Rotate)),
                    Key::Char('s') if !mods.alt => Some(Action::StartModal(Op::Scale)),
                    Key::Char('a') if mods.alt => Some(Action::DeselectAll),
                    Key::Char('a') => Some(Action::SelectAll),
                    Key::Home => Some(Action::FrameAll),
                    _ => None,
                }
            }
            InputEvent::Text(c) => {
                if ctx.text_focus || ctx.modal.is_none() {
                    return None;
                }
                matches!(c, '0'..='9' | '.' | '-').then_some(Action::ModalChar(c))
            }
            InputEvent::PointerMoved(pos) => {
                let last = self.last_pos.replace(pos);
                if ctx.modal.is_some() {
                    return Some(Action::ModalCursor(pos));
                }
                if self.panning {
                    return last.map(|l| Action::Pan(pos - l));
                }
                None
            }
            InputEvent::Button {
                button,
                pressed,
                pos,
                mods,
            } => {
                self.last_pos = Some(pos);
                if button == Button::Middle {
                    if !pressed {
                        self.panning = false;
                    } else if ctx.pointer_in_viewport && ctx.modal.is_none() {
                        self.panning = true;
                    }
                    return None;
                }
                if !pressed {
                    return None;
                }
                if ctx.modal.is_some() {
                    return Some(match button {
                        Button::Left => Action::ModalConfirm,
                        _ => Action::ModalCancel,
                    });
                }
                if button == Button::Left && ctx.pointer_in_viewport {
                    return Some(Action::Click {
                        pos,
                        shift: mods.shift,
                    });
                }
                None
            }
            InputEvent::PointerGone | InputEvent::FocusLost => {
                self.panning = false;
                self.last_pos = None;
                None
            }
            InputEvent::Wheel { amount, pos } => (ctx.pointer_in_viewport && ctx.modal.is_none())
                .then_some(Action::Zoom { amount, pos }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: char) -> InputEvent {
        InputEvent::Key {
            key: Key::Char(c),
            mods: Mods::default(),
        }
    }

    fn ctrl(c: char, shift: bool) -> InputEvent {
        InputEvent::Key {
            key: Key::Char(c),
            mods: Mods {
                ctrl: true,
                shift,
                alt: false,
            },
        }
    }

    const VIEW: RouterCtx = RouterCtx {
        text_focus: false,
        pointer_in_viewport: true,
        modal: None,
    };

    #[test]
    fn pointer_gone_and_focus_loss_end_panning() {
        for gone in [InputEvent::PointerGone, InputEvent::FocusLost] {
            let mut r = InputRouter::new();
            let down = InputEvent::Button {
                button: Button::Middle,
                pressed: true,
                pos: Vec2::ZERO,
                mods: Mods::default(),
            };
            r.route(&down, &VIEW);
            assert!(matches!(
                r.route(&InputEvent::PointerMoved(Vec2::new(5.0, 0.0)), &VIEW),
                Some(Action::Pan(_))
            ));
            assert_eq!(r.route(&gone, &VIEW), None);
            // The release was never seen; moving again must not pan.
            assert_eq!(
                r.route(&InputEvent::PointerMoved(Vec2::new(9.0, 0.0)), &VIEW),
                None
            );
            assert_eq!(
                r.route(&InputEvent::PointerMoved(Vec2::new(12.0, 0.0)), &VIEW),
                None
            );
        }
    }

    #[test]
    fn hotkeys_in_viewport() {
        let mut r = InputRouter::new();
        assert_eq!(
            r.route(&key('g'), &VIEW),
            Some(Action::StartModal(Op::Grab))
        );
        assert_eq!(
            r.route(&key('r'), &VIEW),
            Some(Action::StartModal(Op::Rotate))
        );
        assert_eq!(
            r.route(&key('s'), &VIEW),
            Some(Action::StartModal(Op::Scale))
        );
        assert_eq!(r.route(&key('a'), &VIEW), Some(Action::SelectAll));
        let alt_a = InputEvent::Key {
            key: Key::Char('a'),
            mods: Mods {
                alt: true,
                ..Mods::default()
            },
        };
        assert_eq!(r.route(&alt_a, &VIEW), Some(Action::DeselectAll));
    }

    #[test]
    fn text_focus_swallows_everything() {
        let mut r = InputRouter::new();
        let ctx = RouterCtx {
            text_focus: true,
            ..VIEW
        };
        for ev in [
            key('g'),
            ctrl('z', false),
            ctrl('s', false),
            InputEvent::Text('1'),
        ] {
            assert_eq!(r.route(&ev, &ctx), None, "{ev:?}");
        }
        let modal_ctx = RouterCtx {
            modal: Some(Op::Grab),
            ..ctx
        };
        assert_eq!(r.route(&key('x'), &modal_ctx), None);
    }

    #[test]
    fn pointer_outside_viewport_blocks_single_keys_only() {
        let mut r = InputRouter::new();
        let ctx = RouterCtx {
            pointer_in_viewport: false,
            ..VIEW
        };
        assert_eq!(r.route(&key('g'), &ctx), None);
        assert_eq!(r.route(&ctrl('z', false), &ctx), Some(Action::Undo));
        assert_eq!(r.route(&ctrl('z', true), &ctx), Some(Action::Redo));
        assert_eq!(r.route(&ctrl('y', false), &ctx), Some(Action::Redo));
        assert_eq!(r.route(&ctrl('s', false), &ctx), Some(Action::Save));
        let click = InputEvent::Button {
            button: Button::Left,
            pressed: true,
            pos: Vec2::ZERO,
            mods: Mods::default(),
        };
        assert_eq!(r.route(&click, &ctx), None);
    }

    #[test]
    fn modal_owns_the_keyboard() {
        let mut r = InputRouter::new();
        let ctx = RouterCtx {
            modal: Some(Op::Grab),
            pointer_in_viewport: false,
            ..VIEW
        };
        assert_eq!(r.route(&key('x'), &ctx), Some(Action::ModalAxis(Axis::X)));
        assert_eq!(r.route(&key('y'), &ctx), Some(Action::ModalAxis(Axis::Y)));
        assert_eq!(
            r.route(&InputEvent::Text('7'), &ctx),
            Some(Action::ModalChar('7'))
        );
        assert_eq!(r.route(&InputEvent::Text('g'), &ctx), None);
        assert_eq!(r.route(&key('g'), &ctx), None);
        assert_eq!(r.route(&ctrl('z', false), &ctx), None);
        let esc = InputEvent::Key {
            key: Key::Escape,
            mods: Mods::default(),
        };
        assert_eq!(r.route(&esc, &ctx), Some(Action::ModalCancel));
        let left = |pressed| InputEvent::Button {
            button: Button::Left,
            pressed,
            pos: Vec2::ZERO,
            mods: Mods::default(),
        };
        assert_eq!(r.route(&left(true), &ctx), Some(Action::ModalConfirm));
        assert_eq!(r.route(&left(false), &ctx), None);
        let right = InputEvent::Button {
            button: Button::Right,
            pressed: true,
            pos: Vec2::ZERO,
            mods: Mods::default(),
        };
        assert_eq!(r.route(&right, &ctx), Some(Action::ModalCancel));
        assert_eq!(
            r.route(&InputEvent::PointerMoved(Vec2::new(1.0, 2.0)), &ctx),
            Some(Action::ModalCursor(Vec2::new(1.0, 2.0)))
        );
    }

    #[test]
    fn text_ignored_without_modal() {
        let mut r = InputRouter::new();
        assert_eq!(r.route(&InputEvent::Text('5'), &VIEW), None);
    }

    #[test]
    fn middle_drag_pans_and_zoom_needs_viewport() {
        let mut r = InputRouter::new();
        let mid = |pressed, pos| InputEvent::Button {
            button: Button::Middle,
            pressed,
            pos,
            mods: Mods::default(),
        };
        r.route(&mid(true, Vec2::new(10.0, 10.0)), &VIEW);
        assert_eq!(
            r.route(&InputEvent::PointerMoved(Vec2::new(15.0, 12.0)), &VIEW),
            Some(Action::Pan(Vec2::new(5.0, 2.0)))
        );
        r.route(&mid(false, Vec2::new(15.0, 12.0)), &VIEW);
        assert_eq!(
            r.route(&InputEvent::PointerMoved(Vec2::new(20.0, 20.0)), &VIEW),
            None
        );
        let wheel = InputEvent::Wheel {
            amount: 1.0,
            pos: Vec2::ZERO,
        };
        assert!(r.route(&wheel, &VIEW).is_some());
        let off = RouterCtx {
            pointer_in_viewport: false,
            ..VIEW
        };
        assert!(r.route(&wheel, &off).is_none());
        // A middle press outside the viewport never starts a pan.
        r.route(&mid(true, Vec2::ZERO), &off);
        assert_eq!(
            r.route(&InputEvent::PointerMoved(Vec2::new(3.0, 3.0)), &off),
            None
        );
    }

    #[test]
    fn click_selects_with_shift() {
        let mut r = InputRouter::new();
        let click = InputEvent::Button {
            button: Button::Left,
            pressed: true,
            pos: Vec2::new(4.0, 5.0),
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        };
        assert_eq!(
            r.route(&click, &VIEW),
            Some(Action::Click {
                pos: Vec2::new(4.0, 5.0),
                shift: true
            })
        );
    }

    #[test]
    fn transport_and_key_hotkeys() {
        let mut r = InputRouter::new();
        let k = |key: Key, shift: bool, alt: bool| InputEvent::Key {
            key,
            mods: Mods {
                ctrl: false,
                shift,
                alt,
            },
        };
        let outside = RouterCtx {
            pointer_in_viewport: false,
            ..VIEW
        };
        // Transport keys work anywhere except while typing.
        for ctx in [VIEW, outside] {
            assert_eq!(
                r.route(&k(Key::Space, false, false), &ctx),
                Some(Action::TogglePlay)
            );
            assert_eq!(
                r.route(&k(Key::Left, false, false), &ctx),
                Some(Action::StepFrame(-1))
            );
            assert_eq!(
                r.route(&k(Key::Right, false, false), &ctx),
                Some(Action::StepFrame(1))
            );
            assert_eq!(
                r.route(&k(Key::Left, true, false), &ctx),
                Some(Action::JumpStart)
            );
            assert_eq!(
                r.route(&k(Key::Right, true, false), &ctx),
                Some(Action::JumpEnd)
            );
            assert_eq!(
                r.route(&k(Key::Up, false, false), &ctx),
                Some(Action::JumpKey(1))
            );
            assert_eq!(
                r.route(&k(Key::Down, false, false), &ctx),
                Some(Action::JumpKey(-1))
            );
        }
        let typing = RouterCtx {
            text_focus: true,
            ..VIEW
        };
        assert_eq!(r.route(&k(Key::Space, false, false), &typing), None);
        // Key hotkeys need the pointer over the viewport.
        assert_eq!(
            r.route(&k(Key::Char('i'), false, false), &VIEW),
            Some(Action::InsertKey)
        );
        assert_eq!(
            r.route(&k(Key::Char('i'), false, true), &VIEW),
            Some(Action::DeleteKey)
        );
        assert_eq!(
            r.route(&k(Key::Char('i'), true, false), &VIEW),
            Some(Action::AddIk)
        );
        assert_eq!(r.route(&k(Key::Char('i'), false, false), &outside), None);
        // A running operator swallows them.
        let modal = RouterCtx {
            modal: Some(Op::Grab),
            ..VIEW
        };
        assert_eq!(r.route(&k(Key::Space, false, false), &modal), None);
        assert_eq!(r.route(&k(Key::Char('i'), false, false), &modal), None);
    }
}
