use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, FlowBox, Label, Orientation, PolicyType, ScrolledWindow,
    SelectionMode,
};
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const MEDIA_EXTS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "m2ts", "mts", "m4v", "mpg", "mpeg", "wmv", "flv", "iso",
    "img", "ogv", "ts", "mp3", "flac", "ogg", "opus", "wav", "m4a", "aac", "wma",
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BrowserMode {
    Folder,
    MultiVideo,
}

#[derive(Clone)]
struct ShortcutEntry {
    icon: &'static str,
    label: String,
    path: PathBuf,
    is_drive: bool,
}

#[derive(Clone)]
pub struct FileBrowser {
    pub root: GtkBox,
    sidebar_box: GtkBox,
    crumbs_box: GtkBox,
    grid: FlowBox,
    empty_label: Label,
    confirm_btn: Button,
    title_label: Label,
    back_btn: Button,
    fwd_btn: Button,
    mode: Rc<Cell<BrowserMode>>,
    cur_dir: Rc<RefCell<PathBuf>>,
    history: Rc<RefCell<Vec<PathBuf>>>,
    history_idx: Rc<Cell<usize>>,
    selected: Rc<RefCell<Vec<PathBuf>>>,
    on_done: Rc<RefCell<Option<Box<dyn Fn(Vec<PathBuf>)>>>>,
    on_cancel: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    first_item: Rc<RefCell<Option<Button>>>,
}

impl FileBrowser {
    pub fn new() -> Self {
        let root = GtkBox::new(Orientation::Horizontal, 0);
        root.add_css_class("fb-root");
        root.set_hexpand(true);
        root.set_vexpand(true);

        // ---- Left Sidebar (Nautilus-style TV shortcuts, bookmarks, mounted drives) ----
        let sidebar = GtkBox::new(Orientation::Vertical, 10);
        sidebar.add_css_class("fb-sidebar");
        sidebar.set_size_request(290, -1);

        let sb_header = GtkBox::new(Orientation::Horizontal, 10);
        let title_label = Label::new(Some("Files"));
        title_label.add_css_class("fb-sidebar-title");
        title_label.set_halign(Align::Start);
        title_label.set_hexpand(true);
        sb_header.append(&title_label);
        sidebar.append(&sb_header);

        let sb_scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .build();
        let sidebar_box = GtkBox::new(Orientation::Vertical, 4);
        sb_scroll.set_child(Some(&sidebar_box));
        sidebar.append(&sb_scroll);

        root.append(&sidebar);

        // ---- Main Right Pane (breadcrumb bar + large icon FlowBox grid + footer) ----
        let main = GtkBox::new(Orientation::Vertical, 0);
        main.add_css_class("fb-main");
        main.set_hexpand(true);
        main.set_vexpand(true);

        // Top toolbar matching Nautilus layout
        let toolbar = GtkBox::new(Orientation::Horizontal, 12);
        toolbar.add_css_class("fb-toolbar");

        let back_btn = Button::with_label("‹");
        back_btn.add_css_class("fb-nav-btn");
        let fwd_btn = Button::with_label("›");
        fwd_btn.add_css_class("fb-nav-btn");
        toolbar.append(&back_btn);
        toolbar.append(&fwd_btn);

        let crumbs_scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Automatic)
            .vscrollbar_policy(PolicyType::Never)
            .hexpand(true)
            .build();
        let crumbs_box = GtkBox::new(Orientation::Horizontal, 6);
        crumbs_box.add_css_class("fb-breadcrumb-bar");
        crumbs_scroll.set_child(Some(&crumbs_box));
        toolbar.append(&crumbs_scroll);

        let cancel_btn = Button::with_label("Cancel");
        cancel_btn.add_css_class("tv-btn");
        let confirm_btn = Button::with_label("Select This Folder");
        confirm_btn.add_css_class("tv-btn");
        confirm_btn.add_css_class("tv-btn-primary");
        toolbar.append(&cancel_btn);
        toolbar.append(&confirm_btn);

        main.append(&toolbar);

        // Big icon grid
        let grid_scroll = ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .vscrollbar_policy(PolicyType::Automatic)
            .vexpand(true)
            .hexpand(true)
            .build();
        let grid_wrap = GtkBox::new(Orientation::Vertical, 12);
        grid_wrap.set_margin_start(28);
        grid_wrap.set_margin_end(28);
        grid_wrap.set_margin_top(24);
        grid_wrap.set_margin_bottom(24);

        let empty_label = Label::new(Some("This folder is empty"));
        empty_label.add_css_class("hero-subtitle");
        empty_label.set_halign(Align::Center);
        empty_label.set_margin_top(80);
        empty_label.set_visible(false);
        grid_wrap.append(&empty_label);

        let grid = FlowBox::new();
        grid.set_selection_mode(SelectionMode::None);
        grid.set_homogeneous(true);
        grid.set_column_spacing(20);
        grid.set_row_spacing(20);
        grid.set_max_children_per_line(6);
        grid.set_min_children_per_line(2);
        grid.set_valign(Align::Start);
        grid_wrap.append(&grid);

        grid_scroll.set_child(Some(&grid_wrap));
        main.append(&grid_scroll);

        // Controller hint bar
        let hints = Label::new(Some(
            "D-Pad / Stick Navigate · A Open or Select · B Back · Start Confirm · Select Cancel",
        ));
        hints.add_css_class("hint-key");
        hints.add_css_class("fb-hint-bar");
        hints.set_halign(Align::Center);
        main.append(&hints);

        root.append(&main);

        let start = default_start_dir(BrowserMode::Folder);
        let fb = Self {
            root,
            sidebar_box,
            crumbs_box,
            grid,
            empty_label,
            confirm_btn,
            title_label,
            back_btn,
            fwd_btn,
            mode: Rc::new(Cell::new(BrowserMode::Folder)),
            cur_dir: Rc::new(RefCell::new(start.clone())),
            history: Rc::new(RefCell::new(vec![start])),
            history_idx: Rc::new(Cell::new(0)),
            selected: Rc::new(RefCell::new(Vec::new())),
            on_done: Rc::new(RefCell::new(None)),
            on_cancel: Rc::new(RefCell::new(None)),
            first_item: Rc::new(RefCell::new(None)),
        };

        {
            let b = fb.clone();
            fb.back_btn.connect_clicked(move |_| b.go_back());
        }
        {
            let b = fb.clone();
            fb.fwd_btn.connect_clicked(move |_| b.go_forward());
        }
        {
            let b = fb.clone();
            cancel_btn.connect_clicked(move |_| b.cancel());
        }
        {
            let b = fb.clone();
            fb.confirm_btn.connect_clicked(move |_| b.confirm());
        }

        fb
    }

    pub fn open(
        &self,
        mode: BrowserMode,
        on_done: impl Fn(Vec<PathBuf>) + 'static,
        on_cancel: impl Fn() + 'static,
    ) {
        self.mode.set(mode);
        self.selected.borrow_mut().clear();
        *self.on_done.borrow_mut() = Some(Box::new(on_done));
        *self.on_cancel.borrow_mut() = Some(Box::new(on_cancel));
        let start = default_start_dir(mode);
        *self.cur_dir.borrow_mut() = start.clone();
        *self.history.borrow_mut() = vec![start];
        self.history_idx.set(0);
        self.title_label.set_text(match mode {
            BrowserMode::Folder => "Add Folder",
            BrowserMode::MultiVideo => "New Playlist",
        });
        self.update_confirm_label();
        self.rebuild_all();
        self.focus_first();
    }

    pub fn cancel(&self) {
        *self.on_done.borrow_mut() = None;
        let cb = self.on_cancel.borrow_mut().take();
        self.selected.borrow_mut().clear();
        if let Some(f) = cb {
            f();
        }
    }

    pub fn go_up(&self) {
        let parent = self.cur_dir.borrow().parent().map(|p| p.to_path_buf());
        if let Some(p) = parent {
            self.navigate(p);
        }
    }

    pub fn go_back(&self) {
        let idx = self.history_idx.get();
        if idx > 0 {
            let new_idx = idx - 1;
            self.history_idx.set(new_idx);
            let target = self.history.borrow()[new_idx].clone();
            *self.cur_dir.borrow_mut() = target;
            self.rebuild_all();
            self.focus_first();
        } else {
            self.go_up();
        }
    }

    pub fn go_forward(&self) {
        let idx = self.history_idx.get();
        let len = self.history.borrow().len();
        if idx + 1 < len {
            let new_idx = idx + 1;
            self.history_idx.set(new_idx);
            let target = self.history.borrow()[new_idx].clone();
            *self.cur_dir.borrow_mut() = target;
            self.rebuild_all();
            self.focus_first();
        }
    }

    pub fn confirm(&self) {
        let mode = self.mode.get();
        let results = match mode {
            BrowserMode::Folder => vec![self.cur_dir.borrow().clone()],
            BrowserMode::MultiVideo => self.selected.borrow().clone(),
        };
        let done_cb = self.on_done.borrow_mut().take();
        let cancel_cb = self.on_cancel.borrow_mut().take();
        self.selected.borrow_mut().clear();
        if !results.is_empty() {
            if let Some(f) = done_cb {
                f(results);
            }
        }
        if let Some(f) = cancel_cb {
            f();
        }
    }

    fn navigate(&self, dir: PathBuf) {
        if !dir.is_dir() {
            return;
        }
        {
            let mut hist = self.history.borrow_mut();
            let idx = self.history_idx.get();
            hist.truncate(idx + 1);
            if hist.last() != Some(&dir) {
                hist.push(dir.clone());
                self.history_idx.set(hist.len() - 1);
            }
        }
        *self.cur_dir.borrow_mut() = dir;
        self.rebuild_all();
        self.focus_first();
    }

    fn update_confirm_label(&self) {
        match self.mode.get() {
            BrowserMode::Folder => self.confirm_btn.set_label("Select This Folder"),
            BrowserMode::MultiVideo => {
                let n = self.selected.borrow().len();
                self.confirm_btn
                    .set_label(&format!("Create Playlist ({n})"));
            }
        }
    }

    pub fn focus_first(&self) {
        let target = self
            .first_item
            .borrow()
            .clone()
            .unwrap_or_else(|| self.confirm_btn.clone());
        target.grab_focus();
        let t = target.clone();
        glib::idle_add_local_once(move || {
            if t.is_mapped() {
                t.grab_focus();
            }
        });
    }

    pub fn focus_sidebar(&self) {
        let mut cur = self.sidebar_box.first_child();
        let mut fallback: Option<gtk4::Widget> = None;
        while let Some(w) = cur {
            if w.is::<Button>() {
                if fallback.is_none() {
                    fallback = Some(w.clone());
                }
                if w.has_css_class("fb-sidebar-item-active") {
                    w.grab_focus();
                    return;
                }
            }
            cur = w.next_sibling();
        }
        if let Some(w) = fallback {
            w.grab_focus();
        }
    }

    pub fn focus_toolbar(&self) {
        self.confirm_btn.grab_focus();
    }

    pub fn is_in_sidebar(&self, widget: &gtk4::Widget) -> bool {
        widget.is_ancestor(&self.sidebar_box)
    }

    pub fn is_in_grid(&self, widget: &gtk4::Widget) -> bool {
        widget.is_ancestor(&self.grid)
    }

    pub fn is_in_toolbar(&self, widget: &gtk4::Widget) -> bool {
        widget == self.confirm_btn.upcast_ref::<gtk4::Widget>()
            || widget == self.back_btn.upcast_ref::<gtk4::Widget>()
            || widget == self.fwd_btn.upcast_ref::<gtk4::Widget>()
            || widget.is_ancestor(&self.crumbs_box)
    }

    /// True 2D geometric grid navigation for `FlowBox` tiles.
    /// Pressing Left from column 0 of ANY row jumps cleanly to the sidebar;
    /// pressing Up from row 0 jumps cleanly to the toolbar.
    pub fn move_grid_focus(&self, current: &gtk4::Widget, dir: crate::gamepad::Direction) -> bool {
        use crate::gamepad::Direction;
        let Some(cur_rect) = current.compute_bounds(&self.grid) else {
            return false;
        };
        let cur_cx = cur_rect.x() + cur_rect.width() * 0.5;
        let cur_cy = cur_rect.y() + cur_rect.height() * 0.5;
        let row_tol = cur_rect.height() * 0.45;

        let mut best: Option<(f32, gtk4::Widget)> = None;
        let mut child = self.grid.first_child();
        while let Some(wrapper) = child {
            if let Some(btn) = wrapper.first_child() {
                if &btn != current && btn.is_focusable() {
                    if let Some(r) = btn.compute_bounds(&self.grid) {
                        let cx = r.x() + r.width() * 0.5;
                        let cy = r.y() + r.height() * 0.5;
                        let dx = cx - cur_cx;
                        let dy = cy - cur_cy;
                        let candidate = match dir {
                            Direction::Left if dy.abs() < row_tol && dx < -4.0 => {
                                Some(-dx)
                            }
                            Direction::Right if dy.abs() < row_tol && dx > 4.0 => {
                                Some(dx)
                            }
                            Direction::Up if dy < -row_tol => {
                                Some((-dy) * 1.2 + dx.abs() * 0.8)
                            }
                            Direction::Down if dy > row_tol => {
                                Some(dy * 1.2 + dx.abs() * 0.8)
                            }
                            _ => None,
                        };
                        if let Some(score) = candidate {
                            if best.as_ref().map(|(b, _)| score < *b).unwrap_or(true) {
                                best = Some((score, btn));
                            }
                        }
                    }
                }
            }
            child = wrapper.next_sibling();
        }

        if let Some((_, target)) = best {
            target.grab_focus();
            true
        } else {
            match dir {
                Direction::Left => {
                    self.focus_sidebar();
                    true
                }
                Direction::Up => {
                    self.focus_toolbar();
                    true
                }
                _ => true,
            }
        }
    }

    fn rebuild_all(&self) {
        self.rebuild_sidebar();
        self.rebuild_breadcrumbs();
        self.rebuild_grid();
    }

    fn rebuild_sidebar(&self) {
        while let Some(c) = self.sidebar_box.first_child() {
            self.sidebar_box.remove(&c);
        }
        let cur = self.cur_dir.borrow().clone();
        let (standard, bookmarks, drives) = load_shortcuts();

        for (group_idx, group) in [standard, bookmarks, drives].into_iter().enumerate() {
            if group.is_empty() {
                continue;
            }
            if group_idx > 0 {
                let sep = GtkBox::new(Orientation::Horizontal, 0);
                sep.add_css_class("fb-sidebar-sep");
                self.sidebar_box.append(&sep);
            }
            for sc in group {
                let prefix = if sc.is_drive { "🖴  " } else { "" };
                let btn = Button::new();
                let lbl = Label::new(Some(&format!("{prefix}{}  {}", sc.icon, sc.label)));
                lbl.set_halign(Align::Start);
                btn.set_child(Some(&lbl));
                btn.add_css_class("fb-sidebar-item");
                if cur == sc.path {
                    btn.add_css_class("fb-sidebar-item-active");
                }
                let b = self.clone();
                let p = sc.path.clone();
                btn.connect_clicked(move |_| b.navigate(p.clone()));
                self.sidebar_box.append(&btn);
            }
        }
    }

    fn rebuild_breadcrumbs(&self) {
        while let Some(c) = self.crumbs_box.first_child() {
            self.crumbs_box.remove(&c);
        }
        let cur = self.cur_dir.borrow().clone();
        let mut accum = PathBuf::new();
        let comps: Vec<_> = cur.components().collect();
        for (idx, comp) in comps.iter().enumerate() {
            accum.push(comp.as_os_str());
            let label = match comp {
                std::path::Component::RootDir => "/".to_string(),
                _ => comp.as_os_str().to_string_lossy().to_string(),
            };
            let btn = Button::with_label(&label);
            btn.add_css_class("fb-crumb");
            if idx + 1 == comps.len() {
                btn.add_css_class("fb-crumb-current");
            }
            let b = self.clone();
            let p = accum.clone();
            btn.connect_clicked(move |_| b.navigate(p.clone()));
            self.crumbs_box.append(&btn);
            if idx + 1 < comps.len() && label != "/" {
                let slash = Label::new(Some("/"));
                slash.add_css_class("fb-crumb-sep");
                self.crumbs_box.append(&slash);
            }
        }
    }

    fn rebuild_grid(&self) {
        while let Some(c) = self.grid.first_child() {
            self.grid.remove(&c);
        }
        *self.first_item.borrow_mut() = None;

        let dir = self.cur_dir.borrow().clone();
        let (mut dirs_list, mut files_list) = read_entries(&dir, self.mode.get());
        dirs_list.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
        files_list.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));

        let is_empty = dirs_list.is_empty() && files_list.is_empty();
        self.empty_label.set_visible(is_empty);
        if is_empty {
            return;
        }

        for (path, name) in dirs_list {
            let tile = Button::new();
            tile.add_css_class("fb-tile");
            let vbox = GtkBox::new(Orientation::Vertical, 10);
            vbox.set_halign(Align::Center);
            vbox.set_valign(Align::Center);

            let icon = Label::new(Some("📁"));
            icon.add_css_class("fb-tile-icon-folder");
            let lbl = Label::new(Some(&name));
            lbl.add_css_class("fb-tile-label");
            lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            lbl.set_max_width_chars(16);
            vbox.append(&icon);
            vbox.append(&lbl);
            tile.set_child(Some(&vbox));

            if self.first_item.borrow().is_none() {
                *self.first_item.borrow_mut() = Some(tile.clone());
            }
            let b = self.clone();
            tile.connect_clicked(move |_| b.navigate(path.clone()));
            self.grid.insert(&tile, -1);
            if let Some(child) = tile.parent() {
                child.set_focusable(false);
            }
        }

        for (path, name) in files_list {
            let is_sel = self.selected.borrow().contains(&path);
            let is_audio = is_audio_file(&path);
            let tile = Button::new();
            tile.add_css_class("fb-tile");
            if is_sel {
                tile.add_css_class("fb-tile-selected");
            }
            let vbox = GtkBox::new(Orientation::Vertical, 10);
            vbox.set_halign(Align::Center);
            vbox.set_valign(Align::Center);

            let icon_lbl = Label::new(Some(if is_sel {
                "✓"
            } else if is_audio {
                "♪"
            } else {
                "🎬"
            }));
            icon_lbl.add_css_class("fb-tile-icon-file");
            let lbl = Label::new(Some(&name));
            lbl.add_css_class("fb-tile-label");
            lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            lbl.set_max_width_chars(16);
            vbox.append(&icon_lbl);
            vbox.append(&lbl);
            tile.set_child(Some(&vbox));

            if self.first_item.borrow().is_none() {
                *self.first_item.borrow_mut() = Some(tile.clone());
            }
            let b = self.clone();
            let p = path.clone();
            let tile_ref = tile.clone();
            let icon_ref = icon_lbl.clone();
            tile.connect_clicked(move |_| {
                let now_sel = {
                    let mut sel = b.selected.borrow_mut();
                    if let Some(pos) = sel.iter().position(|x| x == &p) {
                        sel.remove(pos);
                        false
                    } else {
                        sel.push(p.clone());
                        true
                    }
                };
                if now_sel {
                    tile_ref.add_css_class("fb-tile-selected");
                    icon_ref.set_text("✓");
                } else {
                    tile_ref.remove_css_class("fb-tile-selected");
                    icon_ref.set_text(if is_audio { "♪" } else { "🎬" });
                }
                b.update_confirm_label();
            });
            self.grid.insert(&tile, -1);
            if let Some(child) = tile.parent() {
                child.set_focusable(false);
            }
        }
    }
}

fn default_start_dir(mode: BrowserMode) -> PathBuf {
    match mode {
        BrowserMode::MultiVideo => dirs::video_dir()
            .filter(|p| p.exists())
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/")),
        BrowserMode::Folder => dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")),
    }
}

fn load_shortcuts() -> (Vec<ShortcutEntry>, Vec<ShortcutEntry>, Vec<ShortcutEntry>) {
    let mut standard = Vec::new();
    if let Some(home) = dirs::home_dir() {
        standard.push(ShortcutEntry {
            icon: "⌂",
            label: "Home".to_string(),
            path: home,
            is_drive: false,
        });
    }
    for (icon, label, dir) in [
        ("📄", "Documents", dirs::document_dir()),
        ("♪", "Music", dirs::audio_dir()),
        ("🖼", "Pictures", dirs::picture_dir()),
        ("🎬", "Videos", dirs::video_dir()),
        ("↓", "Downloads", dirs::download_dir()),
    ] {
        if let Some(p) = dir.filter(|d| d.exists()) {
            standard.push(ShortcutEntry {
                icon,
                label: label.to_string(),
                path: p,
                is_drive: false,
            });
        }
    }

    // Parse user's custom GTK/Nautilus bookmarks (~/.config/gtk-3.0/bookmarks)
    let mut bookmarks = Vec::new();
    if let Some(cfg) = dirs::config_dir() {
        if let Ok(text) = fs::read_to_string(cfg.join("gtk-3.0").join("bookmarks")) {
            for (path, label) in parse_gtk_bookmarks(&text) {
                if !standard.iter().any(|s| s.path == path)
                    && !bookmarks.iter().any(|b: &ShortcutEntry| b.path == path)
                    && path.exists()
                {
                    bookmarks.push(ShortcutEntry {
                        icon: "★",
                        label,
                        path,
                        is_drive: false,
                    });
                }
            }
        }
    }

    // Detect mounted user drives
    let mut drives = Vec::new();
    #[cfg(unix)]
    {
        let user = std::env::var("USER").unwrap_or_default();
        if !user.is_empty() {
            for base in [
                PathBuf::from("/run/media").join(&user),
                PathBuf::from("/media").join(&user),
            ] {
                if let Ok(rd) = fs::read_dir(&base) {
                    for entry in rd.flatten() {
                        let p = entry.path();
                        if p.is_dir() {
                            let name = entry.file_name().to_string_lossy().to_string();
                            drives.push(ShortcutEntry {
                                icon: "",
                                label: name,
                                path: p,
                                is_drive: true,
                            });
                        }
                    }
                }
            }
        }
    }
    #[cfg(windows)]
    {
        for letter in b'A'..=b'Z' {
            let root = format!("{}:\\", letter as char);
            let p = PathBuf::from(&root);
            if p.exists() {
                drives.push(ShortcutEntry {
                    icon: "",
                    label: root,
                    path: p,
                    is_drive: true,
                });
            }
        }
    }

    (standard, bookmarks, drives)
}

pub fn parse_gtk_bookmarks(contents: &str) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(2, ' ');
        let Some(uri) = parts.next() else { continue };
        let Some(raw_path) = uri.strip_prefix("file://") else {
            continue;
        };
        let decoded = percent_decode(raw_path);
        let path = PathBuf::from(&decoded);
        let label = parts
            .next()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                path.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| decoded.clone())
            });
        out.push((path, label));
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn read_entries(dir: &Path, _mode: BrowserMode) -> (Vec<(PathBuf, String)>, Vec<(PathBuf, String)>) {
    let mut dirs_out = Vec::new();
    let mut files_out = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                dirs_out.push((path, name));
            } else if is_media_file(&path) {
                files_out.push((path, name));
            }
        }
    }
    (dirs_out, files_out)
}

fn is_media_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| MEDIA_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn is_audio_file(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" | "wma")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_media_extensions() {
        assert!(is_media_file(Path::new("/a/movie.mkv")));
        assert!(is_media_file(Path::new("/a/clip.MP4")));
        assert!(is_media_file(Path::new("/a/disc.iso")));
        assert!(is_media_file(Path::new("/a/song.mp3")));
        assert!(!is_media_file(Path::new("/a/notes.txt")));
    }

    #[test]
    fn parses_gtk_bookmarks_with_labels_and_spaces() {
        let sample = "file:///home/user/Projects\nfile:///home/user/My%20Videos Cool%20Stuff\n";
        let parsed = parse_gtk_bookmarks(sample);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], (PathBuf::from("/home/user/Projects"), "Projects".to_string()));
        assert_eq!(parsed[1], (PathBuf::from("/home/user/My Videos"), "Cool%20Stuff".to_string()));
    }
}
