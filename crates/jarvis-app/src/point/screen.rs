//! The shortcut that works in every program, and marking on the screen.
//! Nothing is read from the screen until the owner has marked an area, and then only that area.

use image::RgbImage;

/// A hotkey mark has no requesting conversation.
pub(crate) struct Picture {
    pub image: RgbImage,
    pub from: Option<String>,
}

/// A mark smaller than this was meant as a click, which takes the window under the pointer.
const CLICK: i32 = 6;

/// Screen pixels. The right and bottom edges are outside.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Area {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Area {
    fn between(a: (i32, i32), b: (i32, i32)) -> Area {
        Area { left: a.0.min(b.0), top: a.1.min(b.1), right: a.0.max(b.0), bottom: a.1.max(b.1) }
    }

    fn width(self) -> i32 { self.right - self.left }
    fn height(self) -> i32 { self.bottom - self.top }
    fn is_empty(self) -> bool { self.width() <= 0 || self.height() <= 0 }

    fn inside(self, other: Area) -> Area {
        Area {
            left: self.left.max(other.left), top: self.top.max(other.top),
            right: self.right.min(other.right), bottom: self.bottom.min(other.bottom),
        }
    }
}

/// What the owner is doing with the pointer.
#[derive(Default)]
struct Mark {
    /// The window under the pointer, while no button is down.
    window: Area,
    from: Option<(i32, i32)>,
    to: (i32, i32),
    /// None inside: the owner changed their mind.
    done: Option<Option<Area>>,
}

impl Mark {
    fn press(&mut self, at: (i32, i32)) {
        (self.from, self.to) = (Some(at), at);
    }

    fn dragged(&self) -> Option<Area> {
        let area = Area::between(self.from?, self.to);
        (area.width() >= CLICK && area.height() >= CLICK).then_some(area)
    }

    fn release(&mut self, at: (i32, i32)) {
        if self.from.is_none() { return; }
        self.to = at;
        let area = self.dragged().unwrap_or(self.window);
        self.done = Some((!area.is_empty()).then_some(area));
    }

    fn cancel(&mut self) {
        self.done.get_or_insert(None);
    }
}

/// Blue, green, red and an unused byte for each pixel, as Windows gives them.
fn to_rgb(width: u32, height: u32, bytes: &[u8]) -> Option<RgbImage> {
    RgbImage::from_raw(width, height, bytes.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect())
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::cell::RefCell;
    use std::ptr::{null, null_mut};
    use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Graphics::{Dwm::*, Gdi::*};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*};

    /// This colour is a hole in the dimmed screen.
    const HOLE: COLORREF = 0x0003_0201;
    const FRAME: COLORREF = 0x0070_A8FF;
    const DIM: u8 = 150;
    const LINE: i32 = 4;

    pub struct Shortcut {
        /// Marks without the keys. The thread ends when this is dropped.
        start: Sender<String>,
        pub pictures: Receiver<Result<Picture, String>>,
    }

    impl Shortcut {
        pub fn mark(&self, chat: &str) { self.start.send(chat.to_owned()).ok(); }

        /// A button request ends with a picture or Esc. Hotkey pictures come independently.
        #[cfg(test)]
        pub(crate) fn fixture() -> (Self, impl Fn(Option<RgbImage>), impl FnOnce(RgbImage)) {
            let (start, started) = channel();
            let (tx, pictures) = channel();
            let reply = tx.clone();
            let finish_button = move |image| {
                let chat = started.try_recv().expect("the chat button did not ask for a mark");
                if let Some(image) = image {
                    reply.send(Ok(Picture { image, from: Some(chat) })).unwrap();
                    return;
                }
                let mut mark = Mark::default();
                mark.cancel();
                // No area means the screen worker sends no picture.
                assert_eq!(mark.done, Some(None));
            };
            let hotkey = move |image| tx.send(Ok(Picture { image, from: None })).unwrap();
            (Self { start, pictures }, finish_button, hotkey)
        }
    }

    pub fn register(ctx: egui::Context) -> std::io::Result<Shortcut> {
        let (tx, pictures) = channel();
        let (start, started) = channel();
        std::thread::Builder::new().name("anton-peka".into()).spawn(move || {
            // SAFETY: plain calls for this thread. A null window means this thread's own message queue.
            unsafe {
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let keys = RegisterHotKey(null_mut(), 1, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, u32::from(b'P')) != 0;
                if !keys {
                    tx.send(Err(std::io::Error::last_os_error().to_string())).ok();
                    ctx.request_repaint();
                }
                loop {
                    let from = match started.recv_timeout(Duration::from_millis(60)) {
                        Ok(chat) => Some(chat),
                        Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {
                            let mut msg = MSG::default();
                            if PeekMessageW(&mut msg, null_mut(), WM_HOTKEY, WM_HOTKEY, PM_REMOVE) == 0 { continue; }
                            None
                        }
                    };
                    if let Some(area) = mark() {
                        let screen = GetDC(null_mut());
                        let picture = grab(screen, area).map(|image| Picture { image, from });
                        ReleaseDC(null_mut(), screen);
                        if tx.send(picture.ok_or_else(|| "Bilden kunde inte läsas från skärmen.".into())).is_err() { break; }
                        ctx.request_repaint();
                    }
                    // Keys pressed meanwhile were for the mark that just ended.
                    let mut msg = MSG::default();
                    while PeekMessageW(&mut msg, null_mut(), WM_HOTKEY, WM_HOTKEY, PM_REMOVE) != 0 {}
                }
                if keys { UnregisterHotKey(null_mut(), 1); }
            }
        })?;
        Ok(Shortcut { start, pictures })
    }

    /// Copies one area and nothing around it.
    pub(super) unsafe fn grab(from: HDC, area: Area) -> Option<RgbImage> {
        let (w, h) = (area.width(), area.height());
        if from.is_null() || area.is_empty() { return None; }
        let copy = CreateCompatibleDC(from);
        let bitmap = CreateCompatibleBitmap(from, w, h);
        let old = SelectObject(copy, bitmap);
        let copied = BitBlt(copy, 0, 0, w, h, from, area.left, area.top, SRCCOPY | CAPTUREBLT) != 0;
        SelectObject(copy, old);
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w,
            // Negative: the first row is the top one.
            biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..Default::default()
        };
        let mut bytes = vec![0u8; w as usize * h as usize * 4];
        let rows = if copied { GetDIBits(copy, bitmap, 0, h as u32, bytes.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS) } else { 0 };
        DeleteObject(bitmap);
        DeleteDC(copy);
        if rows == h { to_rgb(w as u32, h as u32, &bytes) } else { None }
    }

    struct Overlay {
        mark: Mark,
        /// All screens together.
        all: Area,
        /// Where the help is written.
        help: Area,
        text: Vec<u16>,
        font: HFONT,
    }

    thread_local! {
        static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn area(r: RECT) -> Area {
        Area { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }

    fn rect(a: Area) -> RECT {
        RECT { left: a.left, top: a.top, right: a.right, bottom: a.bottom }
    }

    unsafe fn monitor(at: (i32, i32)) -> Area {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetMonitorInfoW(MonitorFromPoint(POINT { x: at.0, y: at.1 }, MONITOR_DEFAULTTONEAREST), &mut info);
        area(info.rcMonitor)
    }

    /// The top window under the pointer, below the dimmed one. Its shadow is not a part of it.
    unsafe fn window_at(own: HWND, at: (i32, i32)) -> Area {
        let mut next = GetWindow(own, GW_HWNDNEXT);
        while !next.is_null() {
            let mut cloaked = 0u32;
            DwmGetWindowAttribute(next, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), 4);
            let mut r = RECT::default();
            let style = GetWindowLongPtrW(next, GWL_EXSTYLE) as u32;
            if IsWindowVisible(next) != 0 && IsIconic(next) == 0 && cloaked == 0 && style & WS_EX_TRANSPARENT == 0 {
                if DwmGetWindowAttribute(next, DWMWA_EXTENDED_FRAME_BOUNDS as u32, (&raw mut r).cast(), size_of::<RECT>() as u32) != 0 {
                    GetWindowRect(next, &mut r);
                }
                if at.0 >= r.left && at.0 < r.right && at.1 >= r.top && at.1 < r.bottom {
                    return area(r).inside(monitor(at));
                }
            }
            next = GetWindow(next, GW_HWNDNEXT);
        }
        monitor(at)
    }

    /// Runs until the owner has marked something or given up.
    unsafe fn mark() -> Option<Area> {
        let module = GetModuleHandleW(null());
        let class = wide("AntonPeka");
        // Registering it again fails, and the first one stays.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(answer), hInstance: module, hCursor: LoadCursorW(null_mut(), IDC_CROSS),
            lpszClassName: class.as_ptr(), ..Default::default()
        });
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let all = Area { left: x, top: y, right: x + GetSystemMetrics(SM_CXVIRTUALSCREEN), bottom: y + GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        let mut at = POINT::default();
        GetCursorPos(&mut at);
        let screen = monitor((at.x, at.y));
        let size = (screen.height() / 45).max(18);
        let middle = (screen.left + screen.right) / 2;
        let help = Area { left: middle - size * 18, right: middle + size * 18, top: screen.top + size * 2, bottom: screen.top + size * 4 };
        let font = CreateFontW(-size, 0, 0, 0, 600, 0, 0, 0, u32::from(DEFAULT_CHARSET), 0, 0, u32::from(CLEARTYPE_QUALITY), 0, wide("Segoe UI").as_ptr());
        let title = wide("Anton");
        let window = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, class.as_ptr(), title.as_ptr(), WS_POPUP,
            all.left, all.top, all.width(), all.height(), null_mut(), null_mut(), module, null());
        if window.is_null() {
            DeleteObject(font);
            return None;
        }
        let text = wide(crate::language::tr("Dra runt det du vill fråga om, eller klicka på ett fönster. Esc avbryter."));
        let mut mark = Mark::default();
        mark.window = window_at(window, (at.x, at.y));
        OVERLAY.set(Some(Overlay { mark, all, help, text, font }));
        SetLayeredWindowAttributes(window, HOLE, DIM, LWA_ALPHA | LWA_COLORKEY);
        ShowWindow(window, SW_SHOW);
        SetForegroundWindow(window);
        SetFocus(window);
        let mut msg = MSG::default();
        let done = loop {
            if let Some(done) = OVERLAY.with_borrow(|o| o.as_ref().and_then(|o| o.mark.done)) { break done; }
            if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 { break None; }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        };
        OVERLAY.set(None);
        DestroyWindow(window);
        DeleteObject(font);
        // The picture must not show the dimming, so wait until the screen is drawn without it.
        DwmFlush();
        DwmFlush();
        done
    }

    unsafe extern "system" fn answer(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // Positions are signed: a screen can be to the left of the first one.
        let point = |all: Area| (all.left + i32::from(l as i16), all.top + i32::from((l >> 16) as i16));
        match message {
            WM_ERASEBKGND => return 1,
            WM_PAINT => { paint(window); return 0; }
            WM_MOUSEMOVE => {
                let Some((all, dragging)) = OVERLAY.with_borrow(|o| o.as_ref().map(|o| (o.all, o.mark.from.is_some()))) else { return 0 };
                let at = point(all);
                // Ask Windows before the state is borrowed, because it can send messages back.
                let under = if dragging { None } else { Some(window_at(window, at)) };
                let dirty = OVERLAY.with_borrow_mut(|o| {
                    let o = o.as_mut()?;
                    let before = shown(&o.mark);
                    if let Some(under) = under { o.mark.window = under; }
                    o.mark.to = at;
                    let after = shown(&o.mark);
                    (before != after).then_some([before, after])
                });
                for old in dirty.into_iter().flatten() { redraw(window, all, old); }
                return 0;
            }
            WM_LBUTTONDOWN => {
                SetCapture(window);
                let all = OVERLAY.with_borrow_mut(|o| o.as_mut().map(|o| { o.mark.press(point(o.all)); (o.all, o.mark.window) }));
                if let Some((all, window_area)) = all { redraw(window, all, window_area); }
                return 0;
            }
            WM_LBUTTONUP => {
                OVERLAY.with_borrow_mut(|o| if let Some(o) = o { o.mark.release(point(o.all)) });
                ReleaseCapture();
                return 0;
            }
            WM_RBUTTONDOWN => cancel(),
            WM_KEYDOWN if w == usize::from(VK_ESCAPE) => cancel(),
            // Another program came in front.
            WM_ACTIVATE if w & 0xffff == 0 => cancel(),
            _ => {}
        }
        DefWindowProcW(window, message, w, l)
    }

    fn cancel() {
        // Windows can send these while the window is made or removed.
        OVERLAY.with(|o| if let Ok(mut o) = o.try_borrow_mut() { if let Some(o) = o.as_mut() { o.mark.cancel() } });
    }

    fn shown(mark: &Mark) -> Area {
        if mark.from.is_some() { mark.dragged().unwrap_or_default() } else { mark.window }
    }

    unsafe fn redraw(window: HWND, all: Area, part: Area) {
        let r = RECT { left: part.left - all.left - LINE, top: part.top - all.top - LINE, right: part.right - all.left + LINE, bottom: part.bottom - all.top + LINE };
        InvalidateRect(window, &r, 0);
    }

    unsafe fn paint(window: HWND) {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(window, &mut ps);
        let clip = area(ps.rcPaint);
        OVERLAY.with_borrow(|o| {
            let Some(o) = o.as_ref().filter(|_| !clip.is_empty()) else { return };
            // Drawn beside the screen first, so that nothing flickers.
            let canvas = CreateCompatibleDC(dc);
            let bitmap = CreateCompatibleBitmap(dc, clip.width(), clip.height());
            let old = SelectObject(canvas, bitmap);
            // From here on, positions are the screen's own.
            SetViewportOrgEx(canvas, -clip.left - o.all.left, -clip.top - o.all.top, null_mut());
            let fill = |a: Area, color| {
                let brush = CreateSolidBrush(color);
                FillRect(canvas, &rect(a), brush);
                DeleteObject(brush);
            };
            fill(o.all, 0);
            let old_font = SelectObject(canvas, o.font);
            SetBkMode(canvas, TRANSPARENT as i32);
            SetTextColor(canvas, 0x00FF_FFFF);
            let mut help = rect(o.help);
            DrawTextW(canvas, o.text.as_ptr(), -1, &mut help, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP);
            SelectObject(canvas, old_font);
            let on = shown(&o.mark);
            if !on.is_empty() {
                for edge in [
                    Area { bottom: on.top + LINE, ..on }, Area { top: on.bottom - LINE, ..on },
                    Area { right: on.left + LINE, ..on }, Area { left: on.right - LINE, ..on },
                ] {
                    fill(edge, FRAME);
                }
                // A hole lets the pointer through, so there is one only while the button is held.
                if o.mark.from.is_some() {
                    fill(Area { left: on.left + LINE, top: on.top + LINE, right: on.right - LINE, bottom: on.bottom - LINE }, HOLE);
                }
            }
            SetViewportOrgEx(canvas, 0, 0, null_mut());
            BitBlt(dc, clip.left, clip.top, clip.width(), clip.height(), canvas, 0, 0, SRCCOPY);
            SelectObject(canvas, old);
            DeleteObject(bitmap);
            DeleteDC(canvas);
        });
        EndPaint(window, &ps);
    }

    /// Reads from a picture in memory. A test must never look at the owner's screen.
    #[test]
    fn only_the_marked_pixels_are_copied() {
        unsafe {
            let screen = GetDC(null_mut());
            let (dc, bitmap) = (CreateCompatibleDC(screen), CreateCompatibleBitmap(screen, 40, 30));
            ReleaseDC(null_mut(), screen);
            let old = SelectObject(dc, bitmap);
            for (part, color) in [(Area { left: 0, top: 0, right: 40, bottom: 30 }, 0x0000_00FF), (Area { left: 10, top: 5, right: 14, bottom: 7 }, 0x00FF_0000)] {
                let brush = CreateSolidBrush(color);
                FillRect(dc, &rect(part), brush);
                DeleteObject(brush);
            }
            let picture = grab(dc, Area { left: 10, top: 5, right: 14, bottom: 8 }).unwrap();
            assert!(grab(dc, Area::default()).is_none());
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
            assert_eq!(picture.dimensions(), (4, 3));
            for (_, y, pixel) in picture.enumerate_pixels() {
                assert_eq!(pixel.0, if y < 2 { [0, 0, 255] } else { [255, 0, 0] }, "row {y}");
            }
        }
    }
}

#[cfg(windows)]
pub use win::{register, Shortcut};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_marks_an_area_and_a_click_takes_the_window() {
        let window = Area { left: -200, top: 0, right: 300, bottom: 400 };
        let mut m = Mark { window, ..Default::default() };
        m.release((1, 1));
        assert!(m.done.is_none(), "a button that was held since before counts as nothing");
        m.press((50, 90));
        m.release((-20, 10));
        assert_eq!(m.done, Some(Some(Area { left: -20, top: 10, right: 50, bottom: 90 })));
        let mut m = Mark { window, ..Default::default() };
        m.press((5, 5));
        m.release((7, 6));
        assert_eq!(m.done, Some(Some(window)));
        let mut m = Mark { window, ..Default::default() };
        m.press((5, 5));
        m.cancel();
        assert_eq!(m.done, Some(None));
    }

    #[test]
    fn colours_keep_their_places() {
        assert_eq!(to_rgb(2, 1, &[1, 2, 3, 0, 4, 5, 6, 0]).unwrap().into_raw(), [3, 2, 1, 6, 5, 4]);
        assert!(to_rgb(2, 2, &[0; 4]).is_none());
    }
}
