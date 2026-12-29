//! Turu: macOS: the shell's tab strip in the title bar, beside the window's controls (docs/UI.md,
//! "Nav bar"). The window's picture runs under a transparent title bar; the tab on screen draws its
//! strip there, right of the controls ([`controls`]), and says which part of it takes clicks
//! (`ToShell::TitleBar`). The rest is the title bar still: [`pressed`] drags the window by it, and
//! a double-click does what System Settings says.

use objc2::encode::Encode;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Imp, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{NSApplication, NSEventType, NSView, NSWindow, NSWindowButton};
use objc2_foundation::{NSUserDefaults, ns_string};
use std::ffi::CString;
use winit::platform::macos::WindowAttributesExtMacOS;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowAttributes};

/// Where the controls end when AppKit doesn't say, in points: as on macOS 27.
const CONTROLS_END: f32 = 70.0;

/// A window whose picture runs under its title bar. The title isn't drawn there (the tabs say it),
/// but the window keeps it, for the Window menu, Mission Control and VoiceOver.
pub fn under_title_bar(attributes: WindowAttributes) -> WindowAttributes {
    attributes
        .with_fullsize_content_view(true)
        .with_titlebar_transparent(true)
        .with_title_hidden(true)
}

/// The window's content view, with the marker that this is the main thread.
fn view(window: &Window) -> Option<(MainThreadMarker, Retained<NSView>)> {
    let mtm = MainThreadMarker::new()?;
    let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: winit's handle is its live NSView, and this is the main thread.
    let view = unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) }?;
    Some((mtm, view))
}

fn ns_window(window: &Window) -> Option<Retained<NSWindow>> {
    view(window)?.1.window()
}

/// Where the close, minimize and zoom buttons end, in points from the window's left edge; `None` in
/// full screen, which has none.
pub fn controls(window: &Window) -> Option<f32> {
    if window.fullscreen().is_some() {
        return None;
    }
    let end = ns_window(window)
        .and_then(|window| window.standardWindowButton(NSWindowButton::ZoomButton))
        .map(|button| {
            let frame = button.convertRect_toView(button.bounds(), None);
            (frame.origin.x + frame.size.width) as f32
        })
        .filter(|end| *end > 0.0);
    Some(end.unwrap_or(CONTROLS_END))
}

/// Has the title bar's clicks go to the picture alone. AppKit drags a window by any view under its
/// title bar that `mouseDownCanMoveWindow` allows, as winit's does (it isn't opaque), and takes a
/// double-click there for its own: two quick clicks on a tab, "+" or "›" zoomed the window.
pub fn take_clicks(window: &Window) {
    extern "C-unwind" fn no(_this: &AnyObject, _cmd: Sel) -> Bool {
        Bool::NO
    }
    let Some((_, view)) = view(window) else {
        return;
    };
    let types = CString::new(format!("{}@:", Bool::ENCODING)).expect("an encoding has no NUL");
    let class = std::ptr::from_ref(view.class()).cast_mut();
    // SAFETY: the function has the signature `types` says and NSView declares, and lives for good.
    // winit's class doesn't have the method itself, so this adds it over NSView's; if a later winit
    // does, nothing is replaced.
    let added = unsafe {
        let no: extern "C-unwind" fn(&AnyObject, Sel) -> Bool = no;
        let imp = std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel) -> Bool, Imp>(no);
        objc2::ffi::class_addMethod(class, sel!(mouseDownCanMoveWindow), imp, types.as_ptr())
    };
    if !added.as_bool() {
        tracing::warn!("Shell: the title bar keeps its own clicks");
    }
}

/// The left button went down on an empty part of the title bar: drags the window from there, or on
/// a double-click does what System Settings > Desktop & Dock says (zoom, minimize or nothing).
pub fn pressed(window: &Window) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let double = NSApplication::sharedApplication(mtm)
        .currentEvent()
        .is_some_and(|event| event.r#type() == NSEventType::LeftMouseDown && event.clickCount() == 2);
    if !double {
        if let Err(e) = window.drag_window() {
            tracing::debug!("Shell: couldn't drag the window: {e}");
        }
        return;
    }
    let action = NSUserDefaults::standardUserDefaults().stringForKey(ns_string!("AppleActionOnDoubleClick"));
    match action.map(|action| action.to_string()).as_deref() {
        Some("None") => {}
        Some("Minimize") => window.set_minimized(true),
        _ => {
            if let Some(window) = ns_window(window) {
                window.zoom(None);
            }
        }
    }
}
