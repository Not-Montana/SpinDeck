#![cfg(windows)]

use gtk4::prelude::*;
use std::ffi::c_void;
use std::os::raw::c_char;
use std::ptr;
use std::sync::OnceLock;

const WS_CHILD: u32 = 0x4000_0000;
const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
const WS_DISABLED: u32 = 0x0800_0000;
const WS_EX_TRANSPARENT: isize = 0x0000_0020;
const GWL_EXSTYLE: i32 = -20;

const SW_HIDE: i32 = 0;
const SW_SHOWNOACTIVATE: i32 = 4;

const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;
const SWP_FRAMECHANGED: u32 = 0x0020;
const SWP_SHOWWINDOW: u32 = 0x0040;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOSIZE: u32 = 0x0001;

const BLACK_BRUSH: i32 = 4;
const RGN_OR: i32 = 2;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct WndClassW {
    style: u32,
    lpfn_wnd_proc: Option<unsafe extern "system" fn(isize, u32, usize, isize) -> isize>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: isize,
    h_icon: isize,
    h_cursor: isize,
    hbr_background: isize,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(lp_wnd_class: *const WndClassW) -> u16;
    fn DefWindowProcW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn CreateWindowExW(
        dw_ex_style: u32,
        lp_class_name: *const u16,
        lp_window_name: *const u16,
        dw_style: u32,
        x: i32,
        y: i32,
        n_width: i32,
        n_height: i32,
        hwnd_parent: isize,
        h_menu: isize,
        h_instance: isize,
        lp_param: *mut c_void,
    ) -> isize;
    fn DestroyWindow(hwnd: isize) -> i32;
    fn GetClientRect(hwnd: isize, lp_rect: *mut Rect) -> i32;
    fn ClientToScreen(hwnd: isize, lp_point: *mut Point) -> i32;
    fn SetWindowPos(
        hwnd: isize,
        hwnd_insert_after: isize,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        u_flags: u32,
    ) -> i32;
    fn ShowWindow(hwnd: isize, n_cmd_show: i32) -> i32;
    fn GetWindowLongPtrW(hwnd: isize, n_index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: isize, n_index: i32, dw_new_long: isize) -> isize;
    fn SetWindowRgn(hwnd: isize, hrgn: isize, b_redraw: i32) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn GetStockObject(i: i32) -> isize;
    fn CreateRectRgn(x1: i32, y1: i32, x2: i32, y2: i32) -> isize;
    fn CreateRoundRectRgn(x1: i32, y1: i32, x2: i32, y2: i32, w: i32, h: i32) -> isize;
    fn CombineRgn(hrgn_dst: isize, hrgn_src1: isize, hrgn_src2: isize, i_mode: i32) -> i32;
    fn DeleteObject(ho: isize) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(lp_module_name: *const u16) -> isize;
    fn GetModuleHandleA(lp_module_name: *const c_char) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const c_char) -> *mut c_void;
}

type GdkWin32SurfaceGetHandleFn = unsafe extern "C" fn(*mut c_void) -> isize;

fn resolve_gdk_get_handle() -> Option<GdkWin32SurfaceGetHandleFn> {
    static FN_PTR: OnceLock<Option<GdkWin32SurfaceGetHandleFn>> = OnceLock::new();
    *FN_PTR.get_or_init(|| unsafe {
        for dll in [
            b"libgtk-4-1.dll\0".as_slice(),
            b"gtk-4-1.dll\0".as_slice(),
        ] {
            let hmod = GetModuleHandleA(dll.as_ptr() as *const c_char);
            if !hmod.is_null() {
                let p = GetProcAddress(
                    hmod,
                    b"gdk_win32_surface_get_handle\0".as_ptr() as *const c_char,
                );
                if !p.is_null() {
                    return Some(std::mem::transmute::<*mut c_void, GdkWin32SurfaceGetHandleFn>(p));
                }
            }
        }
        None
    })
}

/// Extracts the underlying Win32 `HWND` from any realized `GtkNative` (`GtkWindow` / `GtkPopover`).
pub fn hwnd_from_native(native: &impl IsA<gtk4::Native>) -> Option<isize> {
    let surface = native.surface()?;
    let get_handle = resolve_gdk_get_handle()?;
    let raw_surface = surface.as_ptr() as *mut c_void;
    let hwnd = unsafe { get_handle(raw_surface) };
    if hwnd != 0 {
        Some(hwnd)
    } else {
        None
    }
}

/// Clips a realized Win32 `GtkWindow` or `GtkPopover` HWND to exact rounded corners
/// matching its CSS `border-radius` (in logical px) so Windows Vulkan popups show
/// crisp rounded corners with zero opaque black corner triangles.
pub fn clip_native_rounded(
    native: &(impl IsA<gtk4::Native> + IsA<gtk4::Widget>),
    radius_logical_px: i32,
) {
    let Some(hwnd) = hwnd_from_native(native) else {
        return;
    };
    let Some(bounds) = client_screen_bounds(hwnd) else {
        return;
    };
    if bounds.w < 4 || bounds.h < 4 {
        return;
    }
    let scale = native.scale_factor().max(1);
    let diam = (radius_logical_px.max(1) * scale * 2)
        .min(bounds.w)
        .min(bounds.h);
    unsafe {
        let rgn = CreateRoundRectRgn(0, 0, bounds.w + 1, bounds.h + 1, diam, diam);
        if rgn != 0 && SetWindowRgn(hwnd, rgn, 1) == 0 {
            DeleteObject(rgn);
        }
    }
}

fn wide_class_name() -> &'static [u16] {
    // "SpinDeckD3D11Host\0"
    static NAME: OnceLock<Vec<u16>> = OnceLock::new();
    NAME.get_or_init(|| {
        "SpinDeckD3D11Host"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    })
}

fn ensure_host_class_registered(hinstance: isize) {
    static REGISTERED: OnceLock<()> = OnceLock::new();
    REGISTERED.get_or_init(|| unsafe {
        let wc = WndClassW {
            style: 0,
            lpfn_wnd_proc: Some(DefWindowProcW),
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinstance,
            h_icon: 0,
            h_cursor: 0,
            hbr_background: GetStockObject(BLACK_BRUSH),
            lpsz_menu_name: ptr::null(),
            lpsz_class_name: wide_class_name().as_ptr(),
        };
        let _ = RegisterClassW(&wc);
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct HostBounds {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Physical-pixel rectangle inside the OSD overlay window to keep visible via `SetWindowRgn`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OsdRect {
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
    pub radius: i32,
}

/// Queries the screen-space client rectangle of `parent_hwnd` in physical pixels.
pub fn client_screen_bounds(parent_hwnd: isize) -> Option<HostBounds> {
    if parent_hwnd == 0 {
        return None;
    }
    unsafe {
        let mut rect = Rect::default();
        if GetClientRect(parent_hwnd, &mut rect) == 0 {
            return None;
        }
        let mut pt = Point { x: 0, y: 0 };
        let _ = ClientToScreen(parent_hwnd, &mut pt);
        Some(HostBounds {
            x: pt.x,
            y: pt.y,
            w: (rect.right - rect.left).max(1),
            h: (rect.bottom - rect.top).max(1),
        })
    }
}

/// Manages a disabled Win32 child `HWND` embedded inside the main GTK4 window
/// for zero-copy native D3D11 `libmpv --wid` playback.
///
/// `WS_DISABLED` ensures the child HWND never steals keyboard focus or mouse input;
/// Windows forwards all pointer & key events directly to the parent GTK4 window.
pub struct WinVideoHost {
    pub parent_hwnd: isize,
    pub video_hwnd: isize,
    last_video_bounds: Option<(i32, i32, bool)>,
    last_osd_state: Option<(HostBounds, bool, bool, Vec<OsdRect>)>,
}

impl WinVideoHost {
    pub fn create(parent_hwnd: isize) -> Option<Self> {
        if parent_hwnd == 0 {
            return None;
        }
        unsafe {
            let hinst = GetModuleHandleW(ptr::null());
            ensure_host_class_registered(hinst);
            let empty_title: [u16; 1] = [0];
            let bounds = client_screen_bounds(parent_hwnd).unwrap_or(HostBounds {
                x: 0,
                y: 0,
                w: 1280,
                h: 720,
            });
            // Created hidden (no WS_VISIBLE) and disabled (WS_DISABLED) so it stays
            // invisible on Home/Library/Music and never captures input from GTK4.
            let child = CreateWindowExW(
                0,
                wide_class_name().as_ptr(),
                empty_title.as_ptr(),
                WS_CHILD | WS_CLIPSIBLINGS | WS_DISABLED,
                0,
                0,
                bounds.w,
                bounds.h,
                parent_hwnd,
                0,
                hinst,
                ptr::null_mut(),
            );
            if child == 0 {
                return None;
            }
            Some(Self {
                parent_hwnd,
                video_hwnd: child,
                last_video_bounds: None,
                last_osd_state: None,
            })
        }
    }

    /// Shows/hides and resizes the embedded D3D11 video child HWND to match the parent client rect.
    pub fn sync_video(&mut self, visible: bool) {
        let Some(bounds) = client_screen_bounds(self.parent_hwnd) else {
            return;
        };
        let key = (bounds.w, bounds.h, visible);
        if self.last_video_bounds == Some(key) {
            return;
        }
        self.last_video_bounds = Some(key);
        unsafe {
            if visible {
                SetWindowPos(
                    self.video_hwnd,
                    0,
                    0,
                    0,
                    bounds.w,
                    bounds.h,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                ShowWindow(self.video_hwnd, SW_SHOWNOACTIVATE);
            } else {
                ShowWindow(self.video_hwnd, SW_HIDE);
            }
        }
    }

    /// Keeps the owned GTK4 OSD window pixel-aligned over the D3D11 video HWND and clips
    /// its Win32 region (`SetWindowRgn`) to ONLY the active OSD bars/drawers/toast so the
    /// live D3D11 video in the middle is 100% uncovered and click-through.
    pub fn sync_osd(
        &mut self,
        osd_hwnd: isize,
        visible: bool,
        click_through: bool,
        rects: &[OsdRect],
    ) {
        if osd_hwnd == 0 {
            return;
        }
        let Some(bounds) = client_screen_bounds(self.parent_hwnd) else {
            return;
        };
        let rect_vec = rects.to_vec();
        if let Some((ref prev_b, prev_v, prev_ct, ref prev_r)) = self.last_osd_state {
            if *prev_b == bounds
                && prev_v == visible
                && prev_ct == click_through
                && *prev_r == rect_vec
            {
                return;
            }
        }
        self.last_osd_state = Some((bounds, visible, click_through, rect_vec));
        unsafe {
            let ex = GetWindowLongPtrW(osd_hwnd, GWL_EXSTYLE);
            let want_ex = if click_through {
                ex | WS_EX_TRANSPARENT
            } else {
                ex & !WS_EX_TRANSPARENT
            };
            if want_ex != ex {
                SetWindowLongPtrW(osd_hwnd, GWL_EXSTYLE, want_ex);
                SetWindowPos(
                    osd_hwnd,
                    0,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
            if visible {
                SetWindowPos(
                    osd_hwnd,
                    0, // HWND_TOP
                    bounds.x,
                    bounds.y,
                    bounds.w,
                    bounds.h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                let mut combined: isize = 0;
                for r in rects {
                    if r.x2 <= r.x1 || r.y2 <= r.y1 {
                        continue;
                    }
                    let part = if r.radius > 0 {
                        let d = (r.radius * 2).min(r.x2 - r.x1).min(r.y2 - r.y1);
                        CreateRoundRectRgn(r.x1, r.y1, r.x2, r.y2, d, d)
                    } else {
                        CreateRectRgn(r.x1, r.y1, r.x2, r.y2)
                    };
                    if part == 0 {
                        continue;
                    }
                    if combined == 0 {
                        combined = part;
                    } else {
                        CombineRgn(combined, combined, part, RGN_OR);
                        DeleteObject(part);
                    }
                }
                if combined == 0 {
                    // Empty region while GTK4 finishes initial layout -> zero black flash
                    // while keeping the HWND mapped so GTK4's frame clock lays out widgets.
                    combined = CreateRectRgn(0, 0, 0, 0);
                }
                if combined != 0 {
                    // On success, Windows owns `combined`; only free it on failure.
                    if SetWindowRgn(osd_hwnd, combined, 1) == 0 {
                        DeleteObject(combined);
                    }
                }
            } else {
                ShowWindow(osd_hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for WinVideoHost {
    fn drop(&mut self) {
        if self.video_hwnd != 0 {
            unsafe {
                DestroyWindow(self.video_hwnd);
            }
            self.video_hwnd = 0;
        }
    }
}
