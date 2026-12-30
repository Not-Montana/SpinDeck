use crate::gamepad::Direction;
use gtk4::gdk::Key;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Editable, GestureClick, Grid, Label, Orientation, Overlay,
    Revealer, RevealerTransitionType,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShiftState {
    Off,
    Once,
    CapsLock,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyKind {
    Char {
        lower: &'static str,
        upper: &'static str,
        symbol: &'static str,
    },
    Backspace,
    Enter,
    Shift,
    Symbols,
    Clear,
    Space,
    CursorLeft,
    CursorRight,
    Hide,
}

#[derive(Clone)]
struct KeySlot {
    button: Button,
    label: Label,
    col_start: i32,
    col_span: i32,
    kind: KeyKind,
}

impl KeySlot {
    fn center_x(&self) -> f64 {
        self.col_start as f64 + (self.col_span as f64) * 0.5
    }
}

struct KeySpec {
    col_span: i32,
    kind: KeyKind,
    hint: Option<&'static str>,
}

const fn ch(lower: &'static str, upper: &'static str, symbol: &'static str) -> KeySpec {
    KeySpec {
        col_span: 2,
        kind: KeyKind::Char {
            lower,
            upper,
            symbol,
        },
        hint: None,
    }
}

const fn sp(col_span: i32, kind: KeyKind, hint: Option<&'static str>) -> KeySpec {
    KeySpec {
        col_span,
        kind,
        hint,
    }
}

// 5-row, 24-unit flush Steam Deck / Big Picture layout (every row sums to 24 units)
const KEY_ROWS: &[&[KeySpec]] = &[
    // Row 0: Numbers / shifted symbols (12 * 2 = 24)
    &[
        ch("1", "!", "1"),
        ch("2", "@", "2"),
        ch("3", "#", "3"),
        ch("4", "$", "4"),
        ch("5", "%", "5"),
        ch("6", "^", "6"),
        ch("7", "&", "7"),
        ch("8", "*", "8"),
        ch("9", "(", "9"),
        ch("0", ")", "0"),
        ch("-", "_", "_"),
        ch("=", "+", "+"),
    ],
    // Row 1: QWERTY + Backspace (10 * 2 + 4 = 24)
    &[
        ch("q", "Q", "!"),
        ch("w", "W", "@"),
        ch("e", "E", "#"),
        ch("r", "R", "$"),
        ch("t", "T", "%"),
        ch("y", "Y", "^"),
        ch("u", "U", "&"),
        ch("i", "I", "*"),
        ch("o", "O", "("),
        ch("p", "P", ")"),
        sp(4, KeyKind::Backspace, Some("X")),
    ],
    // Row 2: ASDF + Enter (10 * 2 + 4 = 24)
    &[
        ch("a", "A", "~"),
        ch("s", "S", "`"),
        ch("d", "D", "|"),
        ch("f", "F", "\\"),
        ch("g", "G", "/"),
        ch("h", "H", "["),
        ch("j", "J", "]"),
        ch("k", "K", "{"),
        ch("l", "L", "}"),
        ch("'", "\"", "="),
        sp(4, KeyKind::Enter, Some("RT")),
    ],
    // Row 3: Shift + ZXCV + Shift (3 + 9 * 2 + 3 = 24)
    &[
        sp(3, KeyKind::Shift, Some("LT")),
        ch("z", "Z", ":"),
        ch("x", "X", ";"),
        ch("c", "C", "'"),
        ch("v", "V", "\""),
        ch("b", "B", "<"),
        ch("n", "N", ">"),
        ch("m", "M", ","),
        ch(",", "<", "."),
        ch(".", ">", "?"),
        sp(3, KeyKind::Shift, None),
    ],
    // Row 4: Symbols, Clear, Spacebar, Cursor L/R, Hide (3 + 3 + 10 + 2 + 2 + 4 = 24)
    &[
        sp(3, KeyKind::Symbols, Some("VIEW")),
        sp(3, KeyKind::Clear, None),
        sp(10, KeyKind::Space, Some("Y")),
        sp(2, KeyKind::CursorLeft, Some("LB")),
        sp(2, KeyKind::CursorRight, Some("RB")),
        sp(4, KeyKind::Hide, Some("B")),
    ],
];

#[derive(Clone)]
pub struct OnScreenKeyboard {
    pub root: GtkBox,
    revealer: Revealer,
    field_tag: Label,
    preview: Label,
    mode_pill: Label,
    rows: Rc<Vec<Vec<KeySlot>>>,
    shift: Rc<Cell<ShiftState>>,
    symbols: Rc<Cell<bool>>,
    cur_row: Rc<Cell<usize>>,
    cur_col: Rc<Cell<usize>>,
    preferred_x: Rc<Cell<f64>>,
    cursor_chars: Rc<Cell<usize>>,
    placeholder: Rc<RefCell<String>>,
    target: Rc<RefCell<Option<Editable>>>,
    on_close: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    open_gen: Rc<Cell<u64>>,
}

impl OnScreenKeyboard {
    pub fn new() -> Self {
        let root = GtkBox::new(Orientation::Vertical, 0);
        root.set_halign(Align::Fill);
        root.set_valign(Align::Fill);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_can_target(false);
        root.set_visible(false);

        let scrim = GtkBox::new(Orientation::Vertical, 0);
        scrim.add_css_class("osk-scrim");
        scrim.set_hexpand(true);
        scrim.set_vexpand(true);

        let revealer = Revealer::new();
        revealer.set_transition_type(RevealerTransitionType::SlideUp);
        revealer.set_transition_duration(160);
        revealer.set_halign(Align::Fill);
        revealer.set_valign(Align::End);
        revealer.set_hexpand(true);

        let panel = GtkBox::new(Orientation::Vertical, 12);
        panel.add_css_class("osk-panel");
        panel.set_halign(Align::Fill);
        panel.set_hexpand(true);

        let inner = GtkBox::new(Orientation::Vertical, 10);
        inner.add_css_class("osk-deck-inner");
        inner.set_halign(Align::Fill);
        inner.set_hexpand(true);

        // Top live input preview bar (Steam Big Picture style)
        let input_bar = GtkBox::new(Orientation::Horizontal, 12);
        input_bar.add_css_class("osk-input-bar");

        let field_tag = Label::new(Some("SEARCH"));
        field_tag.add_css_class("osk-field-tag");
        field_tag.set_valign(Align::Center);

        let preview = Label::new(Some(""));
        preview.add_css_class("osk-preview");
        preview.set_halign(Align::Start);
        preview.set_valign(Align::Center);
        preview.set_hexpand(true);
        preview.set_ellipsize(gtk4::pango::EllipsizeMode::Start);

        let mode_pill = Label::new(Some(""));
        mode_pill.add_css_class("osk-mode-pill");
        mode_pill.set_valign(Align::Center);
        mode_pill.set_visible(false);

        input_bar.append(&field_tag);
        input_bar.append(&preview);
        input_bar.append(&mode_pill);
        inner.append(&input_bar);

        // 24-column flush keycap grid
        let grid = Grid::new();
        grid.add_css_class("osk-grid");
        grid.set_column_homogeneous(true);
        grid.set_row_homogeneous(true);
        grid.set_column_spacing(7);
        grid.set_row_spacing(7);
        grid.set_halign(Align::Fill);
        grid.set_hexpand(true);

        let mut built_rows: Vec<Vec<KeySlot>> = Vec::with_capacity(KEY_ROWS.len());
        for (r_idx, row_specs) in KEY_ROWS.iter().enumerate() {
            let mut row_slots = Vec::with_capacity(row_specs.len());
            let mut col_cursor: i32 = 0;

            for spec in *row_specs {
                let btn = Button::new();
                btn.add_css_class("osk-key");
                btn.set_hexpand(true);
                btn.set_vexpand(false);

                match spec.kind {
                    KeyKind::Char { .. } => {}
                    KeyKind::Enter => btn.add_css_class("osk-key-enter"),
                    KeyKind::Space => btn.add_css_class("osk-key-space"),
                    KeyKind::Hide => btn.add_css_class("osk-key-mod"),
                    _ => btn.add_css_class("osk-key-mod"),
                }

                let main_lbl = Label::new(Some(""));
                main_lbl.add_css_class("osk-key-label");
                main_lbl.set_halign(Align::Center);
                main_lbl.set_valign(Align::Center);

                if let Some(hint_text) = spec.hint {
                    let ov = Overlay::new();
                    ov.set_child(Some(&main_lbl));
                    let hint_lbl = Label::new(Some(hint_text));
                    hint_lbl.add_css_class("osk-key-hint");
                    hint_lbl.set_halign(Align::End);
                    hint_lbl.set_valign(Align::Start);
                    hint_lbl.set_can_target(false);
                    ov.add_overlay(&hint_lbl);
                    btn.set_child(Some(&ov));
                } else {
                    btn.set_child(Some(&main_lbl));
                }

                grid.attach(&btn, col_cursor, r_idx as i32, spec.col_span, 1);

                row_slots.push(KeySlot {
                    button: btn,
                    label: main_lbl,
                    col_start: col_cursor,
                    col_span: spec.col_span,
                    kind: spec.kind,
                });
                col_cursor += spec.col_span;
            }
            built_rows.push(row_slots);
        }
        inner.append(&grid);

        // Steam Deck / Big Picture bottom legend bar
        let footer = GtkBox::new(Orientation::Horizontal, 16);
        footer.add_css_class("osk-footer");
        footer.set_halign(Align::Center);

        for (glyph, cls, desc) in [
            ("A", "osk-glyph-a", "Type"),
            ("X", "osk-glyph-x", "Backspace"),
            ("Y", "osk-glyph-y", "Space"),
            ("LT", "osk-glyph-bumper", "Shift / Caps"),
            ("LB / RB", "osk-glyph-bumper", "Move Cursor"),
            ("RT", "osk-glyph-bumper", "Done"),
            ("VIEW", "osk-glyph-bumper", "Symbols"),
            ("B", "osk-glyph-b", "Hide"),
        ] {
            let item = GtkBox::new(Orientation::Horizontal, 6);
            item.add_css_class("osk-hint-item");
            let g = Label::new(Some(glyph));
            g.add_css_class("osk-glyph");
            g.add_css_class(cls);
            let d = Label::new(Some(desc));
            d.add_css_class("osk-hint-desc");
            item.append(&g);
            item.append(&d);
            footer.append(&item);
        }
        inner.append(&footer);

        panel.append(&inner);
        revealer.set_child(Some(&panel));

        root.append(&scrim);
        root.append(&revealer);

        let osk = Self {
            root,
            revealer,
            field_tag,
            preview,
            mode_pill,
            rows: Rc::new(built_rows),
            shift: Rc::new(Cell::new(ShiftState::Off)),
            symbols: Rc::new(Cell::new(false)),
            cur_row: Rc::new(Cell::new(1)),
            cur_col: Rc::new(Cell::new(4)),
            preferred_x: Rc::new(Cell::new(9.0)),
            cursor_chars: Rc::new(Cell::new(0)),
            placeholder: Rc::new(RefCell::new("Type here…".to_string())),
            target: Rc::new(RefCell::new(None)),
            on_close: Rc::new(RefCell::new(None)),
            open_gen: Rc::new(Cell::new(0)),
        };

        // Click on the dimmed scrim above the keyboard dismisses it
        let click = GestureClick::new();
        {
            let osk_c = osk.clone();
            click.connect_released(move |_, _, _, _| {
                osk_c.close();
            });
        }
        scrim.add_controller(click);

        // Wire click handlers once for all 51 keycaps
        for (r_idx, row) in osk.rows.iter().enumerate() {
            for (c_idx, slot) in row.iter().enumerate() {
                let osk_c = osk.clone();
                slot.button.connect_clicked(move |_| {
                    osk_c.activate_cell(r_idx, c_idx);
                });
            }
        }

        osk.apply_layer();
        osk
    }

    pub fn is_open(&self) -> bool {
        self.revealer.reveals_child()
    }

    pub fn open_for(&self, editable: Editable, prompt: &str, on_close: impl Fn() + 'static) {
        let existing = editable.text().to_string();
        let char_len = existing.chars().count();
        let raw_pos = editable.position();
        let init_pos = if raw_pos < 0 {
            char_len
        } else {
            (raw_pos as usize).min(char_len)
        };

        *self.target.borrow_mut() = Some(editable);
        *self.on_close.borrow_mut() = Some(Box::new(on_close));

        let clean_prompt = prompt.trim();
        let tag = if clean_prompt.is_empty() {
            "TEXT INPUT".to_string()
        } else {
            clean_prompt
                .trim_end_matches('…')
                .trim_end_matches("...")
                .to_uppercase()
        };
        self.field_tag.set_text(&tag);
        *self.placeholder.borrow_mut() = if clean_prompt.is_empty() {
            "Type here…".to_string()
        } else {
            clean_prompt.to_string()
        };

        self.shift.set(ShiftState::Off);
        self.symbols.set(false);
        self.cursor_chars.set(init_pos);
        self.open_gen.set(self.open_gen.get().wrapping_add(1));

        self.apply_layer();
        self.update_preview();

        self.root.set_visible(true);
        self.root.set_can_target(true);
        self.revealer.set_reveal_child(true);

        // Start centered on 'g' (row 2, col 4) like Steam Deck's ergonomic center start
        self.focus_cell(2, 4, true);
        let osk_c = self.clone();
        glib::idle_add_local_once(move || {
            if osk_c.is_open() {
                osk_c.focus_cell(osk_c.cur_row.get(), osk_c.cur_col.get(), false);
            }
        });
    }

    pub fn close(&self) {
        if !self.is_open() {
            return;
        }
        let gen = self.open_gen.get().wrapping_add(1);
        self.open_gen.set(gen);

        self.revealer.set_reveal_child(false);
        self.root.set_can_target(false);

        let cb = self.on_close.borrow_mut().take();
        *self.target.borrow_mut() = None;
        if let Some(f) = cb {
            f();
        }

        let root_c = self.root.clone();
        let gen_cell = self.open_gen.clone();
        glib::timeout_add_local_once(Duration::from_millis(175), move || {
            if gen_cell.get() == gen {
                root_c.set_visible(false);
            }
        });
    }

    pub fn submit(&self) {
        self.flash_kind(KeyKind::Enter);
        let osk_c = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(75), move || {
            osk_c.close();
        });
    }

    pub fn move_cursor(&self, dir: Direction) {
        if !self.is_open() || self.rows.is_empty() {
            return;
        }
        let r = self.cur_row.get();
        let c = self.cur_col.get();

        match dir {
            Direction::Left => {
                let row_len = self.rows[r].len();
                let next_c = if c == 0 { row_len - 1 } else { c - 1 };
                self.focus_cell(r, next_c, true);
            }
            Direction::Right => {
                let row_len = self.rows[r].len();
                let next_c = (c + 1) % row_len;
                self.focus_cell(r, next_c, true);
            }
            Direction::Up => {
                let next_r = if r == 0 { self.rows.len() - 1 } else { r - 1 };
                let target_x = self.preferred_x.get();
                let next_c = self.closest_col_for_x(next_r, target_x);
                self.focus_cell(next_r, next_c, false);
            }
            Direction::Down => {
                let next_r = (r + 1) % self.rows.len();
                let target_x = self.preferred_x.get();
                let next_c = self.closest_col_for_x(next_r, target_x);
                self.focus_cell(next_r, next_c, false);
            }
        }
    }

    pub fn press_focused(&self) {
        if !self.is_open() {
            return;
        }
        self.activate_cell(self.cur_row.get(), self.cur_col.get());
    }

    pub fn backspace(&self) {
        self.flash_kind(KeyKind::Backspace);
        if let Some(ref ed) = *self.target.borrow() {
            let text = ed.text().to_string();
            let char_len = text.chars().count();
            let pos = self.cursor_chars.get().min(char_len);
            if pos > 0 {
                let (before, after) = split_at_char(&text, pos);
                let mut before_owned = before.to_string();
                before_owned.pop();
                let new_text = format!("{before_owned}{after}");
                let new_pos = pos - 1;
                self.cursor_chars.set(new_pos);
                ed.set_text(&new_text);
                ed.set_position(new_pos as i32);
            }
        }
        self.update_preview();
    }

    pub fn clear(&self) {
        self.flash_kind(KeyKind::Clear);
        if let Some(ref ed) = *self.target.borrow() {
            ed.set_text("");
            ed.set_position(0);
        }
        self.cursor_chars.set(0);
        self.update_preview();
    }

    pub fn insert_space(&self) {
        self.flash_kind(KeyKind::Space);
        self.insert_text(" ");
    }

    pub fn move_text_cursor(&self, delta: isize) {
        self.flash_kind(if delta < 0 {
            KeyKind::CursorLeft
        } else {
            KeyKind::CursorRight
        });
        if let Some(ref ed) = *self.target.borrow() {
            let char_len = ed.text().chars().count();
            let cur = self.cursor_chars.get().min(char_len) as isize;
            let next = (cur + delta).clamp(0, char_len as isize) as usize;
            self.cursor_chars.set(next);
            ed.set_position(next as i32);
        }
        self.update_preview();
    }

    pub fn insert_text(&self, s: &str) {
        if let Some(ref ed) = *self.target.borrow() {
            let text = ed.text().to_string();
            let char_len = text.chars().count();
            let pos = self.cursor_chars.get().min(char_len);
            let (before, after) = split_at_char(&text, pos);
            let new_text = format!("{before}{s}{after}");
            let new_pos = pos + s.chars().count();
            self.cursor_chars.set(new_pos);
            ed.set_text(&new_text);
            ed.set_position(new_pos as i32);
        }
        // One-shot shift automatically returns to lowercase after typing one character
        if self.shift.get() == ShiftState::Once && !self.symbols.get() {
            self.shift.set(ShiftState::Off);
            self.apply_layer();
        }
        self.update_preview();
    }

    pub fn cycle_shift(&self) {
        self.flash_kind(KeyKind::Shift);
        if self.symbols.get() {
            self.symbols.set(false);
            self.shift.set(ShiftState::Off);
        } else {
            let next = match self.shift.get() {
                ShiftState::Off => ShiftState::Once,
                ShiftState::Once => ShiftState::CapsLock,
                ShiftState::CapsLock => ShiftState::Off,
            };
            self.shift.set(next);
        }
        self.apply_layer();
        self.update_preview();
    }

    pub fn toggle_symbols(&self) {
        self.flash_kind(KeyKind::Symbols);
        let next = !self.symbols.get();
        self.symbols.set(next);
        if next {
            self.shift.set(ShiftState::Off);
        }
        self.apply_layer();
        self.update_preview();
    }

    /// Physical keyboard integration while OSK is open:
    /// arrow keys navigate the deck, Enter presses focused key, Escape closes,
    /// Backspace deletes, and printable characters type directly at cursor.
    pub fn handle_key(&self, key: Key) -> bool {
        if !self.is_open() {
            return false;
        }
        match key {
            Key::Escape => {
                self.close();
                true
            }
            Key::Up => {
                self.move_cursor(Direction::Up);
                true
            }
            Key::Down => {
                self.move_cursor(Direction::Down);
                true
            }
            Key::Left => {
                self.move_cursor(Direction::Left);
                true
            }
            Key::Right => {
                self.move_cursor(Direction::Right);
                true
            }
            Key::Return | Key::KP_Enter => {
                self.press_focused();
                true
            }
            Key::BackSpace => {
                self.backspace();
                true
            }
            Key::space => {
                self.insert_space();
                true
            }
            _ => {
                if let Some(ch) = key.to_unicode() {
                    if !ch.is_control() {
                        let mut buf = [0u8; 4];
                        self.insert_text(ch.encode_utf8(&mut buf));
                        return true;
                    }
                }
                false
            }
        }
    }

    fn activate_cell(&self, r: usize, c: usize) {
        if r >= self.rows.len() || c >= self.rows[r].len() {
            return;
        }
        self.focus_cell(r, c, true);
        self.flash_cell(r, c);

        match self.rows[r][c].kind {
            KeyKind::Char {
                lower,
                upper,
                symbol,
            } => {
                let s = if self.symbols.get() {
                    symbol
                } else if self.shift.get() != ShiftState::Off {
                    upper
                } else {
                    lower
                };
                self.insert_text(s);
            }
            KeyKind::Backspace => self.backspace(),
            KeyKind::Enter => self.submit(),
            KeyKind::Shift => self.cycle_shift(),
            KeyKind::Symbols => self.toggle_symbols(),
            KeyKind::Clear => self.clear(),
            KeyKind::Space => self.insert_text(" "),
            KeyKind::CursorLeft => self.move_text_cursor(-1),
            KeyKind::CursorRight => self.move_text_cursor(1),
            KeyKind::Hide => self.close(),
        }
    }

    fn closest_col_for_x(&self, row_idx: usize, target_x: f64) -> usize {
        let row = &self.rows[row_idx];
        let mut best_col = 0usize;
        let mut best_dist = f64::INFINITY;
        for (c_idx, slot) in row.iter().enumerate() {
            let start = slot.col_start as f64;
            let end = (slot.col_start + slot.col_span) as f64;
            // If target_x falls directly inside this key's horizontal span, distance is 0
            let dist = if target_x >= start && target_x <= end {
                0.0
            } else {
                (slot.center_x() - target_x).abs()
            };
            if dist < best_dist {
                best_dist = dist;
                best_col = c_idx;
            }
        }
        best_col
    }

    fn focus_cell(&self, r: usize, c: usize, update_pref_x: bool) {
        let old_r = self.cur_row.get();
        let old_c = self.cur_col.get();
        if let Some(old_slot) = self.rows.get(old_r).and_then(|row| row.get(old_c)) {
            old_slot.button.remove_css_class("osk-key-focused");
        }

        let r = r.min(self.rows.len().saturating_sub(1));
        let c = c.min(self.rows[r].len().saturating_sub(1));
        self.cur_row.set(r);
        self.cur_col.set(c);

        let slot = &self.rows[r][c];
        if update_pref_x {
            self.preferred_x.set(slot.center_x());
        }
        slot.button.add_css_class("osk-key-focused");
        slot.button.grab_focus();
    }

    fn flash_cell(&self, r: usize, c: usize) {
        if let Some(slot) = self.rows.get(r).and_then(|row| row.get(c)) {
            let btn = slot.button.clone();
            btn.add_css_class("osk-key-pressed");
            glib::timeout_add_local_once(Duration::from_millis(95), move || {
                btn.remove_css_class("osk-key-pressed");
            });
        }
    }

    fn flash_kind(&self, kind: KeyKind) {
        for (r_idx, row) in self.rows.iter().enumerate() {
            for (c_idx, slot) in row.iter().enumerate() {
                if slot.kind == kind {
                    self.flash_cell(r_idx, c_idx);
                    return;
                }
            }
        }
    }

    fn apply_layer(&self) {
        let is_sym = self.symbols.get();
        let shift = self.shift.get();

        for row in self.rows.iter() {
            for slot in row.iter() {
                slot.button.remove_css_class("osk-key-shift-once");
                slot.button.remove_css_class("osk-key-caps");
                slot.button.remove_css_class("osk-key-active");

                match slot.kind {
                    KeyKind::Char {
                        lower,
                        upper,
                        symbol,
                    } => {
                        let txt = if is_sym {
                            symbol
                        } else if shift != ShiftState::Off {
                            upper
                        } else {
                            lower
                        };
                        slot.label.set_text(txt);
                    }
                    KeyKind::Backspace => slot.label.set_text("⌫"),
                    KeyKind::Enter => slot.label.set_text("Enter"),
                    KeyKind::Shift => {
                        if is_sym {
                            slot.label.set_text("ABC");
                            slot.button.add_css_class("osk-key-active");
                        } else {
                            match shift {
                                ShiftState::Off => slot.label.set_text("⇧ Shift"),
                                ShiftState::Once => {
                                    slot.label.set_text("⇧ Shift");
                                    slot.button.add_css_class("osk-key-shift-once");
                                }
                                ShiftState::CapsLock => {
                                    slot.label.set_text("⇧ CAPS");
                                    slot.button.add_css_class("osk-key-caps");
                                }
                            }
                        }
                    }
                    KeyKind::Symbols => {
                        if is_sym {
                            slot.label.set_text("ABC");
                            slot.button.add_css_class("osk-key-active");
                        } else {
                            slot.label.set_text("?123");
                        }
                    }
                    KeyKind::Clear => slot.label.set_text("Clear"),
                    KeyKind::Space => slot.label.set_text("Space"),
                    KeyKind::CursorLeft => slot.label.set_text("◀"),
                    KeyKind::CursorRight => slot.label.set_text("▶"),
                    KeyKind::Hide => slot.label.set_text("Hide"),
                }
            }
        }

        if is_sym {
            self.mode_pill.set_text("SYMBOLS");
            self.mode_pill.set_visible(true);
        } else {
            match shift {
                ShiftState::Off => self.mode_pill.set_visible(false),
                ShiftState::Once => {
                    self.mode_pill.set_text("SHIFT");
                    self.mode_pill.set_visible(true);
                }
                ShiftState::CapsLock => {
                    self.mode_pill.set_text("CAPS LOCK");
                    self.mode_pill.set_visible(true);
                }
            }
        }
    }

    fn update_preview(&self) {
        let text = self
            .target
            .borrow()
            .as_ref()
            .map(|e| e.text().to_string())
            .unwrap_or_default();

        if text.is_empty() {
            let ph = self.placeholder.borrow().clone();
            self.preview.set_text(&ph);
            self.preview.add_css_class("osk-preview-empty");
        } else {
            let char_len = text.chars().count();
            let pos = self.cursor_chars.get().min(char_len);
            let (before, after) = split_at_char(&text, pos);
            let esc_before = glib::markup_escape_text(before);
            let esc_after = glib::markup_escape_text(after);
            self.preview.set_markup(&format!(
                "{esc_before}<span foreground=\"#2de5ff\" weight=\"heavy\">│</span>{esc_after}"
            ));
            self.preview.remove_css_class("osk-preview-empty");
        }
    }
}

fn split_at_char(text: &str, char_idx: usize) -> (&str, &str) {
    let byte_idx = text
        .char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(text.len());
    text.split_at(byte_idx)
}
