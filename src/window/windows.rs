use crate::motion::Point;
use windows::Win32::{
    Foundation::POINT,
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    },
    UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationSelectionItemPattern,
        UIA_SelectionItemPatternId, UIA_TabItemControlTypeId,
    },
};
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

pub fn position() -> Option<Point> {
    let mut p = windows_sys::Win32::Foundation::POINT::default();
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

struct Tab {
    item: IUIAutomationSelectionItemPattern,
    // Drop the tab reference before leaving COM on the input thread.
    _apartment: Apartment,
}

impl Tab {
    fn pick((x, y): Point, window: HWND) -> Option<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
            let apartment = Apartment;
            let ui: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let walker = ui.ControlViewWalker().ok()?;
            let mut element = ui.ElementFromPoint(POINT { x, y }).ok()?;
            let mut tab = None;
            for _ in 0..20 {
                if element.CurrentControlType().ok()? == UIA_TabItemControlTypeId && tab.is_none() {
                    tab = Some(
                        element
                            .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                                UIA_SelectionItemPatternId,
                            )
                            .ok()?,
                    );
                }
                // The hit can be a tab's icon or text. Only select its tab
                // ancestor after verifying it belongs to this exact window.
                if element.CurrentNativeWindowHandle().ok()?.0 == window {
                    let item = tab?;
                    item.Select().ok()?;
                    return Some(Self {
                        item,
                        _apartment: apartment,
                    });
                }
                element = walker.GetParentElement(&element).ok()?;
            }
        }
        None
    }
}

pub struct Target {
    window: HWND,
    pid: u32,
    tab: Option<Tab>,
}

fn owner(window: HWND) -> Option<u32> {
    let mut pid = 0;
    unsafe {
        if window.is_null()
            || IsWindowVisible(window) == 0
            || window == GetDesktopWindow()
            || window == GetShellWindow()
            || GetWindowLongW(window, GWL_STYLE) as u32 & WS_CHILD != 0
        {
            return None;
        }
        GetWindowThreadProcessId(window, &mut pid);
        let mut name = [0u16; 64];
        let n = GetClassNameW(window, name.as_mut_ptr(), name.len() as i32);
        if n <= 0
            || matches!(
                String::from_utf16_lossy(&name[..n as usize]).as_str(),
                "WorkerW" | "Progman" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            )
        {
            return None;
        }
    }
    (pid != 0 && pid != std::process::id()).then_some(pid)
}

impl Target {
    pub fn pick(point: Point, tab: bool) -> Option<Self> {
        let (x, y) = point;
        let window = unsafe {
            GetAncestor(
                WindowFromPoint(windows_sys::Win32::Foundation::POINT { x, y }),
                GA_ROOT,
            )
        };
        let pid = owner(window)?;
        let tab = if tab {
            Some(Tab::pick(point, window)?)
        } else {
            None
        };
        unsafe {
            SetForegroundWindow(window);
        }
        Some(Self { window, pid, tab })
    }

    pub fn is_tab(&self) -> bool {
        self.tab.is_some()
    }

    pub fn valid(&self) -> bool {
        owner(self.window) == Some(self.pid)
            && self.tab.as_ref().is_none_or(|tab| {
                unsafe { tab.item.CurrentIsSelected() }.is_ok_and(|v| v.as_bool())
            })
    }

    pub fn in_front(&self) -> bool {
        unsafe { GetForegroundWindow() == self.window && IsIconic(self.window) == 0 }
    }

    pub fn minimize(&self, hide: bool) -> bool {
        unsafe {
            if GetWindowLongW(self.window, GWL_STYLE) as u32 & WS_MINIMIZEBOX == 0 {
                return false;
            }
            if (IsIconic(self.window) != 0) != hide {
                let state = if hide { SW_MINIMIZE } else { SW_RESTORE };
                if ShowWindowAsync(self.window, state) == 0 {
                    return false;
                }
                for _ in 0..20 {
                    if (IsIconic(self.window) != 0) == hide {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            if !hide {
                SetForegroundWindow(self.window);
            }
            owner(self.window) == Some(self.pid) && (IsIconic(self.window) != 0) == hide
        }
    }
}
