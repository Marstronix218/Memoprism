//! Reads the visible text of one app's focused window through the macOS
//! Accessibility API. No pixels are captured and Screen Recording permission
//! is not needed: only the Accessibility permission Knov already asks for.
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
    string::{CFString, CFStringRef},
    url::CFURL,
};

use super::{AxNode, AxReading};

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
}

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
        let Some(value) = self.attribute("AXChildren") else {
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
        url: None,
        nodes: Vec::new(),
        focused: focused_node,
        selected_text,
    };
    reading.url = walk(&window, focused.as_ref(), &mut reading.nodes);
    Some(reading)
}

/// Depth-first walk in reading order, collecting text-bearing nodes. Returns
/// the URL of the first web area, so browser pages can be checked against
/// site exclusions.
fn walk(root: &Element, focused: Option<&Element>, out: &mut Vec<AxNode>) -> Option<String> {
    let mut url = None;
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
        if url.is_none() && role == "AXWebArea" {
            url = element.url("AXURL");
        }
        if let Some(mut node) = node_for(&element, role) {
            node.focused = focused.is_some_and(|focused| focused.same_as(&element));
            out.push(node);
        }
        if depth >= MAX_DEPTH {
            continue;
        }
        // Push in reverse so the first child is visited first.
        for child in element.children().into_iter().rev() {
            stack.push((child, depth + 1));
        }
    }
    url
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
