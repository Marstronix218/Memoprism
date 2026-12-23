//! Reads the visible text of one app's focused window through the macOS
//! Accessibility API. No pixels are captured and Screen Recording permission
//! is not needed: only the Accessibility permission Hushprism already asks for.
//!
//! The walk is bounded by node count, depth and wall-clock time, and every
//! AX call has a short messaging timeout, so an unresponsive app can stall a
//! tick for well under a second at worst.

use std::{
    ffi::c_void,
    time::{Duration, Instant},
};

use core_foundation::{
    array::{CFArray, CFArrayRef},
    base::{CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    bundle::CFBundle,
    dictionary::CFDictionary,
    number::CFNumber,
    string::{CFString, CFStringRef},
    url::CFURL,
};

use super::{AxNode, AxReading, Rect, ScreenWindow, VisibleRead};

type AxUiElementRef = *const c_void;
type AxError = i32;

const AX_SUCCESS: AxError = 0;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXUIElementCreateSystemWide() -> AxUiElementRef;
    fn AXUIElementCreateApplication(pid: i32) -> AxUiElementRef;
    fn AXUIElementCopyAttributeValue(
        element: AxUiElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AxError;
    fn AXUIElementSetAttributeValue(
        element: AxUiElementRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> AxError;
    fn AXUIElementSetMessagingTimeout(element: AxUiElementRef, seconds: f32) -> AxError;
    fn AXUIElementGetTypeID() -> core_foundation::base::CFTypeID;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> u8;
    fn AXValueGetTypeID() -> core_foundation::base::CFTypeID;
    fn AXValueGetType(value: CFTypeRef) -> u32;
    /// Private but long-stable (used by window managers): the window server
    /// id of an AX window, which ties it to its `CGWindowList` entry.
    fn _AXUIElementGetWindow(element: AxUiElementRef, window_id: *mut u32) -> AxError;
}

extern "C" {
    fn proc_pidpath(pid: i32, buffer: *mut c_void, size: u32) -> i32;
    fn CFBundleGetValueForInfoDictionaryKey(bundle: CFTypeRef, key: CFStringRef) -> CFTypeRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> CFArrayRef;
    fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(display: u32) -> Rect;
}

const AX_VALUE_CG_POINT: u32 = 1;
const AX_VALUE_CG_SIZE: u32 = 2;
const WINDOW_LIST_ON_SCREEN_ONLY: u32 = 1 << 0;
const WINDOW_LIST_EXCLUDE_DESKTOP: u32 = 1 << 4;
/// AX and the window server can round a window's frame differently.
const BOUNDS_TOLERANCE: f64 = 4.0;

/// Limits for one walk. Web pages and chat apps nest text deeply, so the depth
/// limit is generous while the node and time budgets keep the cost fixed.
const MAX_NODES: usize = 900;
const MAX_DEPTH: usize = 40;
const WALK_BUDGET: Duration = Duration::from_millis(400);
const MESSAGING_TIMEOUT_SECONDS: f32 = 0.2;

/// Containers whose contents are app chrome rather than the user's work.
const SKIPPED_ROLES: &[&str] = &[
    "AXMenuBar",
    "AXMenu",
    "AXMenuItem",
    "AXMenuButton",
    "AXScrollBar",
    "AXRuler",
    "AXGrowArea",
    "AXToolbar",
    "AXTabGroupTabBar",
    "AXSplitter",
];

pub fn trusted() -> bool {
    unsafe { AXIsProcessTrusted() != 0 }
}

/// An owned AX element. AXUIElement is a CFType, so retain/release go through
/// [`CFType`].
struct Element(CFType);

impl Element {
    fn wrap_created(raw: AxUiElementRef) -> Option<Self> {
        (!raw.is_null()).then(|| Self(unsafe { CFType::wrap_under_create_rule(raw) }))
    }

    fn raw(&self) -> AxUiElementRef {
        self.0.as_CFTypeRef()
    }

    fn attribute(&self, name: &str) -> Option<CFType> {
        let key = CFString::new(name);
        let mut value: CFTypeRef = std::ptr::null();
        let error = unsafe {
            AXUIElementCopyAttributeValue(self.raw(), key.as_concrete_TypeRef(), &mut value)
        };
        (error == AX_SUCCESS && !value.is_null())
            .then(|| unsafe { CFType::wrap_under_create_rule(value) })
    }

    fn string(&self, name: &str) -> Option<String> {
        self.attribute(name)?
            .downcast::<CFString>()
            .map(|value| value.to_string())
    }

    fn url(&self, name: &str) -> Option<String> {
        self.attribute(name)?
            .downcast::<CFURL>()
            .map(|value| value.get_string().to_string())
    }

    fn element(&self, name: &str) -> Option<Element> {
        let value = self.attribute(name)?;
        // AX element attributes are returned as AXUIElement values; anything
        // else (a string, a number) is not walkable.
        (value.type_of() == ax_element_type_id()).then_some(Element(value))
    }

    fn children(&self) -> Vec<Element> {
        self.elements("AXChildren")
    }

    fn elements(&self, name: &str) -> Vec<Element> {
        let Some(value) = self.attribute(name) else {
            return vec![];
        };
        if value.type_of() != CFArray::<CFType>::type_id() {
            return vec![];
        }
        let array: CFArray<CFType> =
            unsafe { CFArray::wrap_under_get_rule(value.as_CFTypeRef() as CFArrayRef) };
        array
            .iter()
            .filter(|child| child.type_of() == ax_element_type_id())
            .map(|child| Element((*child).clone()))
            .collect()
    }

    fn set_bool(&self, name: &str, value: bool) {
        let key = CFString::new(name);
        let flag = if value {
            CFBoolean::true_value()
        } else {
            CFBoolean::false_value()
        };
        unsafe {
            AXUIElementSetAttributeValue(
                self.raw(),
                key.as_concrete_TypeRef(),
                flag.as_CFTypeRef(),
            );
        }
    }

    fn same_as(&self, other: &Element) -> bool {
        self.0 == other.0
    }

    /// The window's frame in global display coordinates (origin top left).
    fn frame(&self) -> Option<Rect> {
        let origin = ax_pair(&self.attribute("AXPosition")?, AX_VALUE_CG_POINT)?;
        let size = ax_pair(&self.attribute("AXSize")?, AX_VALUE_CG_SIZE)?;
        Some(Rect {
            x: origin[0],
            y: origin[1],
            width: size[0],
            height: size[1],
        })
    }

    fn window_id(&self) -> Option<u32> {
        let mut id = 0u32;
        let error = unsafe { _AXUIElementGetWindow(self.raw(), &mut id) };
        (error == AX_SUCCESS && id != 0).then_some(id)
    }
}

/// A CGPoint or CGSize held in an AXValue. The value comes from another
/// process, so its type is checked before it is read.
fn ax_pair(value: &CFType, kind: u32) -> Option<[f64; 2]> {
    if value.type_of() != unsafe { AXValueGetTypeID() }
        || unsafe { AXValueGetType(value.as_CFTypeRef()) } != kind
    {
        return None;
    }
    let mut pair = [0f64; 2];
    let ok = unsafe { AXValueGetValue(value.as_CFTypeRef(), kind, pair.as_mut_ptr().cast()) };
    (ok != 0).then_some(pair)
}

/// Bundle ids and names of the app bundles enclosing the process's
/// executable (innermost first), so an app excluded by bundle id or by its
/// bundle name is recognized. `None` when the process has no app bundle or
/// its path cannot be read.
pub fn app_identity(pid: i32) -> Option<Vec<String>> {
    let mut buffer = vec![0u8; 4096];
    let length = unsafe { proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    if length <= 0 {
        return None;
    }
    let path =
        std::path::PathBuf::from(String::from_utf8_lossy(&buffer[..length as usize]).into_owned());
    let mut names = Vec::new();
    // The process name System Events reports can be the executable's name.
    if let Some(executable) = path.file_name() {
        names.push(executable.to_string_lossy().into_owned());
    }
    let mut in_bundle = false;
    for bundle_path in path
        .ancestors()
        .filter(|ancestor| ancestor.extension().is_some_and(|ext| ext == "app"))
    {
        in_bundle = true;
        if let Some(stem) = bundle_path.file_stem() {
            names.push(stem.to_string_lossy().into_owned());
        }
        let Some(bundle) = CFURL::from_path(bundle_path, true).and_then(CFBundle::new) else {
            continue;
        };
        for key in ["CFBundleIdentifier", "CFBundleName", "CFBundleDisplayName"] {
            let key = CFString::from_static_string(key);
            // Get rule; NULL when the key (or the Info.plist) is missing.
            let value = unsafe {
                CFBundleGetValueForInfoDictionaryKey(
                    bundle.as_CFTypeRef(),
                    key.as_concrete_TypeRef(),
                )
            };
            if value.is_null() {
                continue;
            }
            let value = unsafe { CFType::wrap_under_get_rule(value) };
            if let Some(value) = value.downcast::<CFString>() {
                names.push(value.to_string());
            }
        }
    }
    in_bundle.then_some(names)
}

fn ax_element_type_id() -> core_foundation::base::CFTypeID {
    unsafe { AXUIElementGetTypeID() }
}

/// Sets the global AX messaging timeout, so no single AX call can block the
/// collector for long. Retried on later reads until it succeeds.
fn ensure_global_timeout() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static SET: AtomicBool = AtomicBool::new(false);
    if SET.load(Ordering::Relaxed) {
        return;
    }
    if let Some(system) = Element::wrap_created(unsafe { AXUIElementCreateSystemWide() }) {
        let error =
            unsafe { AXUIElementSetMessagingTimeout(system.raw(), MESSAGING_TIMEOUT_SECONDS) };
        if error == AX_SUCCESS {
            SET.store(true, Ordering::Relaxed);
        }
    }
}

/// Reads the focused window of the process `pid`. `enable_electron` asks
/// Chromium-based apps (Electron, which builds its AX tree only on request)
/// to expose their tree; the caller does this once per process.
pub fn read_focused_window(pid: i32, enable_electron: bool) -> Option<AxReading> {
    ensure_global_timeout();
    let app = Element::wrap_created(unsafe { AXUIElementCreateApplication(pid) })?;
    if enable_electron {
        app.set_bool("AXManualAccessibility", true);
    }
    let window = app
        .element("AXFocusedWindow")
        .or_else(|| app.element("AXMainWindow"))?;
    let focused = app.element("AXFocusedUIElement");
    let focused_node = focused.as_ref().and_then(|element| {
        let role = element.string("AXRole")?;
        node_for(element, role)
    });
    // The selection is read only from an element that passed the secure-field
    // check in `node_for`.
    let selected_text = match (&focused, &focused_node) {
        (Some(element), Some(_)) => element.string("AXSelectedText"),
        _ => None,
    };
    let mut reading = AxReading {
        window_title: window.string("AXTitle"),
        focused: focused_node,
        selected_text,
        ..AxReading::default()
    };
    walk(&window, focused.as_ref(), &mut reading);
    Some(reading)
}

/// Reads the window of `pid` whose frame matches `bounds`: a window visible
/// on some display without keyboard focus. Returns `None` when no window
/// matches, or when `skip_focused` is set and the match is the app's focused
/// window (already read as the focused window). The focused field and the
/// selection are not read: the user is not typing in this window.
pub fn read_window_at(window: &ScreenWindow, skip_focused: bool) -> VisibleRead {
    ensure_global_timeout();
    let Some(app) = Element::wrap_created(unsafe { AXUIElementCreateApplication(window.pid) })
    else {
        return VisibleRead::Missing;
    };
    let candidates = app.elements("AXWindows");
    // The window server id identifies the window exactly; same-sized windows
    // (native tabs, stacked documents) make the frame ambiguous, so the frame
    // is used only when it picks out a single window.
    let by_id = candidates
        .iter()
        .find(|candidate| candidate.window_id() == Some(window.window_id));
    let ids_known = candidates
        .iter()
        .any(|candidate| candidate.window_id().is_some());
    let matched = match by_id {
        Some(found) => Element(found.0.clone()),
        // Ids work but none matches: the window is not among the app's AX
        // windows, and a same-sized sibling must not be read in its place.
        None if ids_known => return VisibleRead::Missing,
        None => {
            let mut near = candidates.iter().filter(|candidate| {
                candidate
                    .frame()
                    .is_some_and(|frame| frame.near(&window.bounds, BOUNDS_TOLERANCE))
            });
            match (near.next(), near.next()) {
                (Some(only), None) => Element(only.0.clone()),
                _ => return VisibleRead::Missing,
            }
        }
    };
    if skip_focused
        && app
            .element("AXFocusedWindow")
            .is_some_and(|focused| focused.same_as(&matched))
    {
        return VisibleRead::Focused;
    }
    let mut reading = AxReading {
        window_title: matched.string("AXTitle"),
        ..AxReading::default()
    };
    walk(&matched, None, &mut reading);
    VisibleRead::Read(Box::new(reading))
}

/// Bounds of every active display, in global coordinates.
pub fn displays() -> Vec<Rect> {
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    let error = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if error != 0 {
        return vec![];
    }
    let mut bounds: Vec<Rect> = Vec::new();
    for id in &ids[..(count as usize).min(ids.len())] {
        let rect = unsafe { CGDisplayBounds(*id) };
        // Mirrored displays share bounds; each area is read once.
        if !bounds.contains(&rect) {
            bounds.push(rect);
        }
    }
    bounds
}

/// On-screen windows, front to back. Only the owner, layer, opacity and
/// frame are read; window names (which would need Screen Recording
/// permission) are not requested, and no pixels are captured.
pub fn on_screen_windows() -> Vec<ScreenWindow> {
    let raw = unsafe {
        CGWindowListCopyWindowInfo(WINDOW_LIST_ON_SCREEN_ONLY | WINDOW_LIST_EXCLUDE_DESKTOP, 0)
    };
    if raw.is_null() {
        return vec![];
    }
    let list: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(raw) };
    list.iter()
        .filter_map(|entry| {
            let info = entry.downcast::<CFDictionary>()?;
            let info: CFDictionary<CFString, CFType> =
                unsafe { CFDictionary::wrap_under_get_rule(info.as_concrete_TypeRef()) };
            let number = |dict: &CFDictionary<CFString, CFType>, key: &'static str| {
                dict.find(CFString::from_static_string(key))?
                    .downcast::<CFNumber>()?
                    .to_f64()
            };
            let bounds = info
                .find(CFString::from_static_string("kCGWindowBounds"))?
                .downcast::<CFDictionary>()?;
            let bounds: CFDictionary<CFString, CFType> =
                unsafe { CFDictionary::wrap_under_get_rule(bounds.as_concrete_TypeRef()) };
            Some(ScreenWindow {
                window_id: number(&info, "kCGWindowNumber")? as u32,
                pid: number(&info, "kCGWindowOwnerPID")? as i32,
                // A window without an owner name still hides what is behind
                // it, so it is kept (and later checked by bundle identity).
                app_name: info
                    .find(CFString::from_static_string("kCGWindowOwnerName"))
                    .and_then(|name| name.downcast::<CFString>())
                    .map(|name| name.to_string())
                    .unwrap_or_default(),
                layer: number(&info, "kCGWindowLayer")? as i64,
                alpha: number(&info, "kCGWindowAlpha").unwrap_or(1.0),
                bounds: Rect {
                    x: number(&bounds, "X")?,
                    y: number(&bounds, "Y")?,
                    width: number(&bounds, "Width")?,
                    height: number(&bounds, "Height")?,
                },
            })
        })
        .collect()
}

/// Depth-first walk in reading order, collecting text-bearing nodes into
/// `reading`. Records the URL of every web area (split views and frames hold
/// several pages), so each can be checked against site exclusions.
fn walk(root: &Element, focused: Option<&Element>, reading: &mut AxReading) {
    let started = Instant::now();
    let mut stack: Vec<(Element, usize)> = vec![(Element(root.0.clone()), 0)];
    let mut visited = 0usize;
    while let Some((element, depth)) = stack.pop() {
        visited += 1;
        if visited > MAX_NODES || started.elapsed() > WALK_BUDGET {
            break;
        }
        let role = element.string("AXRole").unwrap_or_default();
        if SKIPPED_ROLES.contains(&role.as_str()) {
            continue;
        }
        if role == "AXWebArea" {
            match element.url("AXURL") {
                Some(url) => {
                    if reading.url.is_none() {
                        reading.url = Some(url.clone());
                    }
                    reading.page_urls.push(url);
                }
                None => reading.unaddressed_pages = true,
            }
        }
        if let Some(mut node) = node_for(&element, role) {
            node.focused = focused.is_some_and(|focused| focused.same_as(&element));
            reading.nodes.push(node);
        }
        if depth >= MAX_DEPTH {
            continue;
        }
        // Push in reverse so the first child is visited first.
        for child in element.children().into_iter().rev() {
            stack.push((child, depth + 1));
        }
    }
}

/// The text a single element carries, read according to its role. Secure
/// text fields are never read.
fn node_for(element: &Element, role: String) -> Option<AxNode> {
    let subrole = element.string("AXSubrole");
    if subrole.as_deref() == Some("AXSecureTextField") || role == "AXSecureTextField" {
        return None;
    }
    let text = match role.as_str() {
        "AXStaticText" | "AXTextArea" | "AXTextField" | "AXComboBox" | "AXSearchField" => {
            element.string("AXValue")
        }
        "AXHeading" | "AXWebArea" | "AXWindow" | "AXCell" => element
            .string("AXTitle")
            .or_else(|| element.string("AXDescription")),
        "AXImage" => element.string("AXDescription"),
        _ => None,
    }?;
    Some(AxNode {
        role,
        subrole,
        text,
        focused: false,
    })
}
