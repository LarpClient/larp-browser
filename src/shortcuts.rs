//! Keyboard shortcuts (Ctrl+T, Ctrl+W, Ctrl+Tab, ...).
//!
//! Keys go to whichever webview has focus, and WebView2 swallows some of them
//! (Ctrl+T, Ctrl+Tab, Ctrl+1..9) before page scripts see them. So shortcuts are
//! caught with WebView2's AcceleratorKeyPressed event, plus tao keyboard events
//! for when the outer window itself has focus.

use tao::keyboard::{KeyCode, ModifiersState};
use wry::WebView;

/// Maps a key + modifiers to a browser command, if it is a shortcut.
pub fn command_for(key: KeyCode, m: ModifiersState) -> Option<String> {
    let (ctrl, shift, alt) = (m.control_key(), m.shift_key(), m.alt_key());
    let digit = |k: KeyCode| match k {
        KeyCode::Digit1 => Some(1),
        KeyCode::Digit2 => Some(2),
        KeyCode::Digit3 => Some(3),
        KeyCode::Digit4 => Some(4),
        KeyCode::Digit5 => Some(5),
        KeyCode::Digit6 => Some(6),
        KeyCode::Digit7 => Some(7),
        KeyCode::Digit8 => Some(8),
        _ => None,
    };
    let cmd = if ctrl && !alt {
        match key {
            KeyCode::KeyF => "find",
            KeyCode::KeyS if shift => "screenshot-area",
            KeyCode::Equal | KeyCode::NumpadAdd => "zoom-in",
            KeyCode::Minus | KeyCode::NumpadSubtract => "zoom-out",
            KeyCode::Digit0 | KeyCode::Numpad0 => "zoom-reset",
            KeyCode::KeyT if shift => "restoretab",
            KeyCode::KeyN if shift => "privatetab",
            KeyCode::KeyT => "newtab",
            KeyCode::KeyW | KeyCode::F4 => "closetab",
            KeyCode::KeyL => "focusurl",
            KeyCode::KeyR => "reload",
            KeyCode::KeyD => "bookmark",
            KeyCode::KeyH => "history",
            KeyCode::KeyB if shift => "bookmarks",
            KeyCode::KeyQ if shift => "quit",
            KeyCode::Comma => "settings",
            KeyCode::Tab if shift => "prevtab",
            KeyCode::Tab => "nexttab",
            KeyCode::PageUp => "prevtab",
            KeyCode::PageDown => "nexttab",
            KeyCode::Digit9 => "lasttab",
            k => return digit(k).map(|d| format!("tabnum:{d}")),
        }
    } else if alt && !ctrl {
        match key {
            KeyCode::ArrowLeft => "back",
            KeyCode::ArrowRight => "forward",
            KeyCode::Home => "home",
            KeyCode::KeyD => "focusurl",
            KeyCode::KeyF => "menu",
            _ => return None,
        }
    } else {
        match key {
            KeyCode::F5 => "reload",
            KeyCode::F6 => "focusurl",
            KeyCode::F10 => "menu",
            KeyCode::F9 => "reader",
            KeyCode::Escape if shift => "tasks",
            _ => return None,
        }
    };
    Some(cmd.to_string())
}

/// Windows virtual-key code -> tao KeyCode, for the keys used in shortcuts.
#[cfg(windows)]
fn vk_to_keycode(vk: u32) -> Option<KeyCode> {
    Some(match vk {
        0x09 => KeyCode::Tab,
        0x21 => KeyCode::PageUp,
        0x22 => KeyCode::PageDown,
        0x24 => KeyCode::Home,
        0x25 => KeyCode::ArrowLeft,
        0x27 => KeyCode::ArrowRight,
        0x31 => KeyCode::Digit1,
        0x32 => KeyCode::Digit2,
        0x33 => KeyCode::Digit3,
        0x34 => KeyCode::Digit4,
        0x35 => KeyCode::Digit5,
        0x36 => KeyCode::Digit6,
        0x37 => KeyCode::Digit7,
        0x38 => KeyCode::Digit8,
        0x39 => KeyCode::Digit9,
        0x42 => KeyCode::KeyB,
        0x44 => KeyCode::KeyD,
        0x46 => KeyCode::KeyF,
        0x48 => KeyCode::KeyH,
        0x4C => KeyCode::KeyL,
        0x4E => KeyCode::KeyN,
        0x51 => KeyCode::KeyQ,
        0x52 => KeyCode::KeyR,
        0x54 => KeyCode::KeyT,
        0x57 => KeyCode::KeyW,
        0x73 => KeyCode::F4,
        0x74 => KeyCode::F5,
        0x75 => KeyCode::F6,
        0x79 => KeyCode::F10,
        0x78 => KeyCode::F9,
        0x1B => KeyCode::Escape,
        0x30 => KeyCode::Digit0,
        0x53 => KeyCode::KeyS,
        0xBB => KeyCode::Equal,
        0xBD => KeyCode::Minus,
        0x6B => KeyCode::NumpadAdd,
        0x6D => KeyCode::NumpadSubtract,
        0x60 => KeyCode::Numpad0,
        0xBC => KeyCode::Comma,
        _ => return None,
    })
}

/// Catches shortcuts inside a webview before the page sees them and passes
/// the command to `on_command`.
#[cfg(windows)]
pub fn install(view: &WebView, on_command: impl Fn(String) + 'static) {
    use webview2_com::AcceleratorKeyPressedEventHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
        COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN, COREWEBVIEW2_PHYSICAL_KEY_STATUS,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_SHIFT,
    };
    use wry::WebViewExtWindows;

    let controller = view.controller();
    let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        unsafe {
            let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
            args.KeyEventKind(&mut kind)?;
            if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
            {
                return Ok(());
            }
            let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
            args.PhysicalKeyStatus(&mut status)?;
            let mut vk = 0u32;
            args.VirtualKey(&mut vk)?;

            let down = |k: VIRTUAL_KEY| GetKeyState(k.0 as i32) < 0;
            let mut mods = ModifiersState::empty();
            mods.set(ModifiersState::CONTROL, down(VK_CONTROL));
            mods.set(ModifiersState::SHIFT, down(VK_SHIFT));
            mods.set(ModifiersState::ALT, down(VK_MENU));
            #[cfg(debug_assertions)]
            if std::env::var_os("LARP_DEBUG_KEYS").is_some() {
                eprintln!("[larp] key vk=0x{vk:02X} mods={mods:?}");
            }

            if let Some(cmd) = vk_to_keycode(vk).and_then(|k| command_for(k, mods)) {
                args.SetHandled(true)?;
                // Ignore auto-repeat, so holding Ctrl+W doesn't close every tab.
                if !status.WasKeyDown.as_bool() {
                    on_command(cmd);
                }
            }
        }
        Ok(())
    }));
    let mut token = 0i64;
    unsafe {
        let _ = controller.add_AcceleratorKeyPressed(&handler, &mut token);
    }
}

#[cfg(not(windows))]
pub fn install(_view: &WebView, _on_command: impl Fn(String) + 'static) {}
