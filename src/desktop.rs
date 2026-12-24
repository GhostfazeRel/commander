//! What Commander does on the desktop besides its window: the tray icon, alerts, and saying why there is no window.

use crate::server::{App, call};
use crate::window;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread;

/// Off with --web, so nothing pops up on a machine that is used over SSH.
static ON: AtomicBool = AtomicBool::new(false);

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Turn on alerts and put the icon in the tray. A desktop without a tray is fine.
pub fn start(app: Arc<App>, show: Sender<()>) {
    ON.store(true, Ordering::Relaxed);
    os::tray(app, show);
}

/// Bring the window back. `show` wakes the main thread, which opens a new one.
pub fn show(show: &Sender<()>) {
    if !window::focus() {
        let _ = show.send(());
    }
}

/// The same checks as the Quit button: not in the middle of an installation.
fn quit(app: Arc<App>) {
    thread::spawn(move || {
        if let Err((_, e)) = call(&app, "quit", Some(&json!({}))) {
            notify("Commander", &e);
        }
    });
}

/// The news whose switch is on in a server's automation, as one text.
pub fn chosen(auto: &Value, news: &[(&str, String)]) -> Option<String> {
    let lines: Vec<_> = news.iter().filter(|n| auto[n.0] == true).map(|n| n.1.as_str()).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// A desktop notification. Names from games and configs end up here.
pub fn notify(title: &str, body: &str) {
    let clean = |text: &str| text.chars().filter(|c| !c.is_control() || *c == '\n').take(300).collect::<String>();
    os::notify(&clean(title), &clean(body));
}

/// The window didn't open. Never disappear without saying why.
pub fn no_window(why: &str) {
    let program = if cfg!(windows) { "commander.exe" } else { "commander" };
    os::problem(&format!(
        "Commander can't open its window: {why}\nIt needs a desktop and a working graphics driver. Without them, for example over SSH, \
         quit a Commander that still runs and start it with --web to use it in the browser: {program} --web"
    ));
}

/// Take the tray icon away before the program ends. Windows would leave a dead one behind.
pub fn remove() {
    os::remove();
}

/// Lets the Commander that already runs put its window in front of ours.
pub fn allow_focus() {
    os::allow_focus();
}

/// A mint "C" with a dot on graphite, as RGBA.
fn icon(size: usize) -> Vec<u8> {
    let half = size as f32 / 2.0;
    (0..size * size)
        .flat_map(|i| {
            let (x, y) = ((i % size) as f32 + 0.5 - half, (i / size) as f32 + 0.5 - half);
            let r = x.hypot(y) / size as f32;
            let ring = (0.24..0.4).contains(&r) && !(x > 0.0 && y.abs() < half * 0.34);
            if ring || r < 0.09 { [0x8f, 0xd9, 0xc4, 0xff] } else { [0x11, 0x12, 0x15, 0xff] }
        })
        .collect()
}

#[cfg(not(any(windows, target_os = "linux")))]
mod os {
    pub fn tray(_: std::sync::Arc<crate::server::App>, _: std::sync::mpsc::Sender<()>) {}
    pub fn notify(_: &str, _: &str) {}
    pub fn problem(text: &str) {
        eprintln!("{text}");
    }
    pub fn remove() {}
    pub fn allow_focus() {}
}

#[cfg(target_os = "linux")]
mod os {
    use super::*;
    use ksni::blocking::TrayMethods;
    use ksni::menu::StandardItem;
    use std::collections::HashMap;
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::Value as Hint;

    struct Tray {
        app: Arc<App>,
        show: Sender<()>,
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "commander".into()
        }

        fn title(&self) -> String {
            "Commander".into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let mut data = icon(32);
            data.chunks_exact_mut(4).for_each(|p| p.rotate_right(1)); // ARGB
            vec![ksni::Icon { width: 32, height: 32, data }]
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            show(&self.show);
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            let open = StandardItem { label: "Open Commander".into(), activate: Box::new(|t: &mut Self| show(&t.show)), ..Default::default() };
            let end = StandardItem { label: "Quit".into(), activate: Box::new(|t: &mut Self| quit(t.app.clone())), ..Default::default() };
            vec![open.into(), end.into()]
        }
    }

    pub fn tray(app: Arc<App>, show: Sender<()>) {
        thread::spawn(move || {
            // The tray may start after us at login, so don't give up when there is none yet.
            if let Ok(handle) = (Tray { app, show }).assume_sni_available(true).spawn() {
                std::mem::forget(handle); // it lasts as long as the program
            }
        });
    }

    fn send(title: &str, body: &str) -> zbus::Result<()> {
        let name = "org.freedesktop.Notifications";
        let session = Connection::session()?;
        let service = Proxy::new(&session, name, "/org/freedesktop/Notifications", name)?;
        let mut body = body.to_string();
        let can: Vec<String> = service.call("GetCapabilities", &())?;
        if can.iter().any(|c| c == "body-markup") {
            body = body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        }
        let (actions, hints) = (Vec::<&str>::new(), HashMap::<&str, Hint>::new());
        let _: u32 = service.call("Notify", &("Commander", 0u32, "", title, body, actions, hints, -1i32))?;
        Ok(())
    }

    pub fn notify(title: &str, body: &str) {
        let _ = send(title, body); // no notification service is not an error
    }

    pub fn problem(text: &str) {
        eprintln!("{text}");
        notify("Commander", text); // started from the app launcher, there is no terminal
    }

    pub fn remove() {}

    pub fn allow_focus() {}
}

#[cfg(windows)]
mod os {
    use super::*;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicPtr, AtomicU32};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const CLICKED: u32 = WM_APP + 1;
    const OPEN: usize = 1;
    const QUIT: usize = 2;
    static TRAY: OnceLock<(Arc<App>, Sender<()>)> = OnceLock::new();
    static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
    /// Sent when Explorer starts again and has forgotten all icons.
    static TASKBAR: AtomicU32 = AtomicU32::new(0);

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// Copy into a fixed field, keeping its last 0.
    fn fill(field: &mut [u16], text: &str) {
        let end = field.len() - 1;
        field[..end].iter_mut().zip(text.encode_utf16()).for_each(|(to, c)| *to = c);
    }

    fn data(window: HWND) -> NOTIFYICONDATAW {
        // SAFETY: a plain C struct for which all zeros is valid.
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = window;
        data.uID = 1;
        data
    }

    fn add(window: HWND) {
        let mut pixels = icon(32);
        pixels.chunks_exact_mut(4).for_each(|p| p.swap(0, 2)); // BGRA
        let mask = [0u8; 32 * 4];
        let mut data = data(window);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = CLICKED;
        fill(&mut data.szTip, "Commander");
        // SAFETY: the pixel and mask buffers have the size of a 32x32 icon, and `data` is filled in.
        unsafe {
            data.hIcon = CreateIcon(null_mut(), 32, 32, 1, 32, mask.as_ptr(), pixels.as_ptr());
            Shell_NotifyIconW(NIM_ADD, &data);
            DestroyIcon(data.hIcon); // the tray keeps its own copy
        }
    }

    fn menu(window: HWND) {
        let Some((app, open)) = TRAY.get() else { return };
        let (first, second) = (wide("Open Commander"), wide("Quit"));
        // SAFETY: the menu lives only inside this block, and the texts outlive it.
        let picked = unsafe {
            let menu = CreatePopupMenu();
            AppendMenuW(menu, MF_STRING, OPEN, first.as_ptr());
            AppendMenuW(menu, MF_STRING, QUIT, second.as_ptr());
            let mut at = POINT { x: 0, y: 0 };
            GetCursorPos(&mut at);
            SetForegroundWindow(window); // or the menu stays when you click elsewhere
            let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, 0, window, null());
            DestroyMenu(menu);
            picked as usize
        };
        match picked {
            OPEN => show(open),
            QUIT => quit(app.clone()),
            _ => {}
        }
    }

    unsafe extern "system" fn receive(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if message == CLICKED {
            match l as u32 {
                WM_LBUTTONUP => TRAY.get().into_iter().for_each(|(_, open)| show(open)),
                WM_RBUTTONUP => menu(window),
                _ => {}
            }
            return 0;
        }
        if message == TASKBAR.load(Ordering::Relaxed) {
            add(window);
        }
        // SAFETY: passes on exactly what Windows gave us.
        unsafe { DefWindowProcW(window, message, w, l) }
    }

    pub fn tray(app: Arc<App>, show: Sender<()>) {
        let _ = TRAY.set((app, show));
        // The icon needs a window of its own and a thread that reads its messages.
        thread::spawn(|| {
            let (class, title) = (wide("CommanderTray"), wide("Commander"));
            // SAFETY: the class and title outlive the window, and `receive` has the signature Windows expects.
            unsafe {
                TASKBAR.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Ordering::Relaxed);
                let mut kind: WNDCLASSW = std::mem::zeroed();
                kind.lpfnWndProc = Some(receive);
                kind.hInstance = GetModuleHandleW(null());
                kind.lpszClassName = class.as_ptr();
                RegisterClassW(&kind);
                // Never shown. A message-only window would not hear about a new taskbar.
                let window = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0, null_mut(), null_mut(), kind.hInstance, null());
                if window.is_null() {
                    return;
                }
                WINDOW.store(window, Ordering::Release);
                add(window);
                let mut message: MSG = std::mem::zeroed();
                while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        });
    }

    /// Shown as a balloon of the tray icon, which Windows 10 and 11 turn into a notification.
    pub fn notify(title: &str, body: &str) {
        let window = WINDOW.load(Ordering::Acquire);
        if window.is_null() {
            return;
        }
        let mut data = data(window);
        data.uFlags = NIF_INFO;
        fill(&mut data.szInfoTitle, title);
        fill(&mut data.szInfo, body);
        // SAFETY: `data` is filled in and its texts end in 0.
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }

    pub fn problem(text: &str) {
        let (text, title) = (wide(text), wide("Commander"));
        // SAFETY: both texts end in 0.
        unsafe {
            MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
        }
    }

    pub fn remove() {
        let window = WINDOW.load(Ordering::Acquire);
        if !window.is_null() {
            // SAFETY: `data` names our own icon.
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &data(window));
            }
        }
    }

    pub fn allow_focus() {
        // SAFETY: takes a plain number; u32::MAX means any program.
        unsafe {
            AllowSetForegroundWindow(u32::MAX);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alerts_follow_the_switches() {
        let news = [("notifyCrash", "Crashed.".to_string()), ("notifyJoin", "Joined: Al".to_string())];
        assert_eq!(chosen(&json!({"notifyCrash": true, "notifyJoin": false}), &news).unwrap(), "Crashed.");
        assert_eq!(chosen(&json!({"notifyCrash": true, "notifyJoin": true}), &news).unwrap(), "Crashed.\nJoined: Al");
        assert!(chosen(&json!({"notifyStartStop": true}), &news).is_none());
        assert_eq!(icon(32).len(), 32 * 32 * 4);
    }
}
