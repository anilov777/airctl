use crate::motion::Point;
use core_foundation::{
    base::{CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    number::CFNumber,
    string::CFString,
};
use core_graphics::{
    event::CGEvent,
    event_source::{CGEventSource, CGEventSourceStateID},
};

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementCreateSystemWide() -> CFTypeRef;
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementGetPid(element: CFTypeRef, pid: *mut i32) -> i32;
    fn AXUIElementCopyElementAtPosition(
        element: CFTypeRef,
        x: f32,
        y: f32,
        out: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: CFTypeRef,
        key: CFTypeRef,
        out: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementSetAttributeValue(element: CFTypeRef, key: CFTypeRef, value: CFTypeRef) -> i32;
    fn AXUIElementPerformAction(element: CFTypeRef, action: CFTypeRef) -> i32;
}

pub fn position() -> Option<Point> {
    let source = CGEventSource::new(CGEventSourceStateID::CombinedSessionState).ok()?;
    let p = CGEvent::new(source).ok()?.location();
    Some((p.x.round() as i32, p.y.round() as i32))
}

// Only wrap +1 references from Create and Copy calls. CFType releases them.
unsafe fn owned(raw: CFTypeRef) -> Option<CFType> {
    (!raw.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(raw) })
}

fn read(element: &CFType, name: &str) -> Option<CFType> {
    let mut value = std::ptr::null();
    unsafe {
        if AXUIElementCopyAttributeValue(
            element.as_CFTypeRef(),
            CFString::new(name).as_CFTypeRef(),
            &mut value,
        ) != 0
        {
            return None;
        }
        owned(value)
    }
}

fn flag(element: &CFType, name: &str) -> Option<bool> {
    let value = read(element, name)?;
    if value == CFBoolean::true_value().as_CFType() {
        return Some(true);
    }
    if value == CFBoolean::false_value().as_CFType() {
        return Some(false);
    }
    Some(value.downcast::<CFNumber>()?.to_i32()? != 0)
}

fn set(element: &CFType, name: &str, on: bool) -> bool {
    unsafe {
        AXUIElementSetAttributeValue(
            element.as_CFTypeRef(),
            CFString::new(name).as_CFTypeRef(),
            CFBoolean::from(on).as_CFTypeRef(),
        ) == 0
    }
}

fn perform(element: &CFType, action: &str) -> bool {
    unsafe {
        AXUIElementPerformAction(element.as_CFTypeRef(), CFString::new(action).as_CFTypeRef()) == 0
    }
}

fn role(element: &CFType) -> Option<String> {
    Some(read(element, "AXRole")?.downcast::<CFString>()?.to_string())
}

fn tab_at(mut element: CFType) -> Option<CFType> {
    for _ in 0..10 {
        let kind = role(&element)?;
        if kind == "AXWindow" {
            return None;
        }
        let parent = read(&element, "AXParent")?;
        if kind == "AXTab" || (kind == "AXRadioButton" && role(&parent)? == "AXTabGroup") {
            return perform(&element, "AXPress").then_some(element);
        }
        element = parent;
    }
    None
}

pub struct Target {
    app: CFType,
    window: CFType,
    tab: Option<CFType>,
}

impl Target {
    pub fn pick((x, y): Point, tab: bool) -> Option<Self> {
        let system = unsafe { owned(AXUIElementCreateSystemWide())? };
        let mut found = std::ptr::null();
        if unsafe {
            AXUIElementCopyElementAtPosition(system.as_CFTypeRef(), x as f32, y as f32, &mut found)
        } != 0
        {
            return None;
        }
        let item = unsafe { owned(found)? };
        let window = if role(&item)? == "AXWindow" {
            item.clone()
        } else {
            read(&item, "AXWindow")?
        };
        let mut pid = 0;
        if unsafe { AXUIElementGetPid(window.as_CFTypeRef(), &mut pid) } != 0
            || pid <= 0
            || pid as u32 == std::process::id()
        {
            return None;
        }
        let app = unsafe { owned(AXUIElementCreateApplication(pid))? };
        let tab = if tab { Some(tab_at(item)?) } else { None };
        let target = Self { app, window, tab };
        target.raise();
        Some(target)
    }

    fn raise(&self) {
        set(&self.app, "AXFrontmost", true);
        set(&self.window, "AXMain", true);
        perform(&self.window, "AXRaise");
    }

    pub fn is_tab(&self) -> bool {
        self.tab.is_some()
    }

    pub fn valid(&self) -> bool {
        role(&self.window).as_deref() == Some("AXWindow")
            && self.tab.as_ref().is_none_or(|tab| {
                read(tab, "AXWindow").as_ref() == Some(&self.window)
                    && flag(tab, "AXSelected").or_else(|| flag(tab, "AXValue")) == Some(true)
            })
    }

    pub fn in_front(&self) -> bool {
        flag(&self.app, "AXFrontmost") == Some(true)
            && read(&self.app, "AXFocusedWindow").as_ref() == Some(&self.window)
            && flag(&self.window, "AXMinimized") != Some(true)
    }

    pub fn minimize(&self, hide: bool) -> bool {
        if !set(&self.window, "AXMinimized", hide) {
            return false;
        }
        if !hide {
            self.raise();
        }
        true
    }
}
