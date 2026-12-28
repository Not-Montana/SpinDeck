use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, Editable, Label, Orientation, Revealer, RevealerTransitionType};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum OskLayer {
    Lower,
    Upper,
    Symbols,
}

const ROWS_LOWER: &[&[&str]] = &[
    &["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
    &["q", "w", "e", "r", "t", "y", "u", "i", "o", "p"],
    &["a", "s", "d", "f", "g", "h", "j", "k", "l", "-"],
    &["⇧", "z", "x", "c", "v", "b", "n", "m", ".", "⌫"],
];

const ROWS_UPPER: &[&[&str]] = &[
    &["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
    &["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P"],
    &["A", "S", "D", "F", "G", "H", "J", "K", "L", "_"],
    &["⇧", "Z", "X", "C", "V", "B", "N", "M", ".", "⌫"],
];

const ROWS_SYMBOLS: &[&[&str]] = &[
    &["!", "@", "#", "$", "%", "^", "&", "*", "(", ")"],
    &["/", "\\", ":", ";", "'", "\"", "?", ",", "[", "]"],
    &["+", "=", "<", ">", "{", "}", "|", "~", "`", "-"],
    &["ABC", "_", ".", ":", "/", " ", " ", " ", " ", "⌫"],
];

#[derive(Clone)]
pub struct OnScreenKeyboard {
    pub revealer: Revealer,
    preview: Label,
    keys_box: GtkBox,
    layer: Rc<Cell<OskLayer>>,
    target: Rc<RefCell<Option<Editable>>>,
    first_key: Rc<RefCell<Option<Button>>>,
    on_close: Rc<RefCell<Option<Box<dyn Fn()>>>>,
}

impl OnScreenKeyboard {
    pub fn new() -> Self {
        let revealer = Revealer::new();
        revealer.set_transition_type(RevealerTransitionType::SlideUp);
        revealer.set_transition_duration(180);
        revealer.set_halign(Align::Center);
        revealer.set_valign(Align::End);
        revealer.set_margin_bottom(22);
        revealer.set_can_target(false);
        revealer.set_visible(false);

        let card = GtkBox::new(Orientation::Vertical, 10);
        card.add_css_class("osk-panel");

        let header = GtkBox::new(Orientation::Horizontal, 16);
        let preview = Label::new(Some(""));
        preview.add_css_class("osk-preview");
        preview.set_halign(Align::Start);
        preview.set_hexpand(true);
        preview.set_ellipsize(gtk4::pango::EllipsizeMode::Start);

        let hint = Label::new(Some("A Type · X Backspace · LB Shift · RB Symbols · B Done"));
        hint.add_css_class("hint-key");
        hint.set_halign(Align::End);
        hint.set_valign(Align::Center);

        header.append(&preview);
        header.append(&hint);
        card.append(&header);

        let keys_box = GtkBox::new(Orientation::Vertical, 7);
        keys_box.set_halign(Align::Center);
        card.append(&keys_box);

        revealer.set_child(Some(&card));

        let osk = Self {
            revealer,
            preview,
            keys_box,
            layer: Rc::new(Cell::new(OskLayer::Lower)),
            target: Rc::new(RefCell::new(None)),
            first_key: Rc::new(RefCell::new(None)),
            on_close: Rc::new(RefCell::new(None)),
        };
        osk.rebuild_keys();
        osk
    }

    pub fn is_open(&self) -> bool {
        self.revealer.reveals_child()
    }

    pub fn open_for(&self, editable: Editable, on_close: impl Fn() + 'static) {
        *self.target.borrow_mut() = Some(editable);
        *self.on_close.borrow_mut() = Some(Box::new(on_close));
        self.layer.set(OskLayer::Lower);
        self.update_preview();
        self.rebuild_keys();
        self.revealer.set_visible(true);
        self.revealer.set_can_target(true);
        self.revealer.set_reveal_child(true);
        self.focus_first_key();
    }

    pub fn close(&self) {
        if !self.is_open() {
            return;
        }
        self.revealer.set_reveal_child(false);
        self.revealer.set_can_target(false);
        self.revealer.set_visible(false);
        let cb = self.on_close.borrow_mut().take();
        *self.target.borrow_mut() = None;
        if let Some(f) = cb {
            f();
        }
    }

    pub fn backspace(&self) {
        if let Some(ref ed) = *self.target.borrow() {
            let mut text = ed.text().to_string();
            text.pop();
            ed.set_text(&text);
            ed.set_position(-1);
        }
        self.update_preview();
    }

    pub fn clear(&self) {
        if let Some(ref ed) = *self.target.borrow() {
            ed.set_text("");
        }
        self.update_preview();
    }

    pub fn insert_text(&self, s: &str) {
        if let Some(ref ed) = *self.target.borrow() {
            let mut text = ed.text().to_string();
            text.push_str(s);
            ed.set_text(&text);
            ed.set_position(-1);
        }
        self.update_preview();
    }

    pub fn toggle_shift(&self) {
        let next = match self.layer.get() {
            OskLayer::Lower => OskLayer::Upper,
            OskLayer::Upper => OskLayer::Lower,
            OskLayer::Symbols => OskLayer::Upper,
        };
        self.layer.set(next);
        self.rebuild_keys();
        self.focus_first_key();
    }

    pub fn toggle_symbols(&self) {
        let next = match self.layer.get() {
            OskLayer::Symbols => OskLayer::Lower,
            _ => OskLayer::Symbols,
        };
        self.layer.set(next);
        self.rebuild_keys();
        self.focus_first_key();
    }

    fn update_preview(&self) {
        let text = self
            .target
            .borrow()
            .as_ref()
            .map(|e| e.text().to_string())
            .unwrap_or_default();
        if text.is_empty() {
            self.preview.set_text("Search…");
            self.preview.add_css_class("osk-preview-empty");
        } else {
            self.preview.set_text(&format!("{text}▏"));
            self.preview.remove_css_class("osk-preview-empty");
        }
    }

    fn focus_first_key(&self) {
        if let Some(ref btn) = *self.first_key.borrow() {
            btn.grab_focus();
            let b = btn.clone();
            let rev = self.revealer.clone();
            glib::idle_add_local_once(move || {
                if rev.reveals_child() {
                    b.grab_focus();
                }
            });
        }
    }

    fn rebuild_keys(&self) {
        while let Some(child) = self.keys_box.first_child() {
            self.keys_box.remove(&child);
        }
        *self.first_key.borrow_mut() = None;

        let rows = match self.layer.get() {
            OskLayer::Lower => ROWS_LOWER,
            OskLayer::Upper => ROWS_UPPER,
            OskLayer::Symbols => ROWS_SYMBOLS,
        };

        for (r_idx, row) in rows.iter().enumerate() {
            let hbox = GtkBox::new(Orientation::Horizontal, 7);
            hbox.set_halign(Align::Center);
            for (c_idx, &label) in row.iter().enumerate() {
                if label == " " {
                    continue;
                }
                let btn = Button::with_label(label);
                btn.add_css_class("osk-key");
                if matches!(label, "⇧" | "⌫" | "ABC") {
                    btn.add_css_class("osk-key-wide");
                }
                if r_idx == 1 && c_idx == 0 {
                    *self.first_key.borrow_mut() = Some(btn.clone());
                }
                let osk = self.clone();
                let key_str = label.to_string();
                btn.connect_clicked(move |_| match key_str.as_str() {
                    "⇧" => osk.toggle_shift(),
                    "ABC" => osk.toggle_symbols(),
                    "⌫" => osk.backspace(),
                    s => osk.insert_text(s),
                });
                hbox.append(&btn);
            }
            self.keys_box.append(&hbox);
        }

        // Bottom action row
        let bottom = GtkBox::new(Orientation::Horizontal, 8);
        bottom.set_halign(Align::Center);
        bottom.set_margin_top(2);

        let sym_btn = Button::with_label(if self.layer.get() == OskLayer::Symbols {
            "ABC"
        } else {
            "?123"
        });
        sym_btn.add_css_class("osk-key");
        sym_btn.add_css_class("osk-key-wide");
        {
            let osk = self.clone();
            sym_btn.connect_clicked(move |_| osk.toggle_symbols());
        }

        let space_btn = Button::with_label("SPACE");
        space_btn.add_css_class("osk-key");
        space_btn.add_css_class("osk-key-space");
        {
            let osk = self.clone();
            space_btn.connect_clicked(move |_| osk.insert_text(" "));
        }

        let clear_btn = Button::with_label("CLEAR");
        clear_btn.add_css_class("osk-key");
        clear_btn.add_css_class("osk-key-wide");
        {
            let osk = self.clone();
            clear_btn.connect_clicked(move |_| osk.clear());
        }

        let done_btn = Button::with_label("DONE");
        done_btn.add_css_class("osk-key");
        done_btn.add_css_class("osk-key-done");
        {
            let osk = self.clone();
            done_btn.connect_clicked(move |_| osk.close());
        }

        bottom.append(&sym_btn);
        bottom.append(&space_btn);
        bottom.append(&clear_btn);
        bottom.append(&done_btn);
        self.keys_box.append(&bottom);
    }
}
