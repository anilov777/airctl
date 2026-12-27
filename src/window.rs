use crate::{commands::WindowAction, motion::Point};

#[cfg(windows)]
#[path = "window/windows.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "window/macos.rs"]
mod native;
pub use native::position;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Status {
    #[default]
    Off,
    Window,
    Tab,
    Minimized,
    Miss,
    Inactive,
    CannotChange,
    Preview,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "",
            Self::Window => "Window selected",
            Self::Tab => "Tab selected",
            Self::Minimized => "Window minimized",
            Self::Miss => "Point at a window or supported tab and select it again",
            Self::Inactive => "Bring the selected window or tab forward to zoom",
            Self::CannotChange => "This window could not be minimized or restored",
            Self::Preview => "Preview only. No window changes",
        }
    }

    pub fn framing(self) -> bool {
        matches!(
            self,
            Self::Window | Self::Tab | Self::Inactive | Self::CannotChange | Self::Preview
        )
    }
}

#[derive(Default)]
pub struct Selection {
    target: Option<native::Target>,
}

impl Selection {
    pub fn apply(&mut self, action: WindowAction, point: Option<Point>, preview: bool) -> Status {
        use WindowAction::*;
        if action == Clear {
            self.target = None;
            return Status::Off;
        }
        if preview {
            return Status::Preview;
        }
        if matches!(action, SelectWindow | SelectTab) {
            // A failed selection must never leave the previous window armed.
            self.target = point.and_then(|p| native::Target::pick(p, action == SelectTab));
        }
        let Some(target) = &self.target else {
            return Status::Miss;
        };
        if !target.valid() {
            self.target = None;
            return Status::Miss;
        }
        if action == Minimize {
            return if target.minimize(true) {
                Status::Minimized
            } else {
                Status::CannotChange
            };
        }
        if action == Restore && !target.minimize(false) {
            return Status::CannotChange;
        }
        if !target.in_front() {
            return Status::Inactive;
        }
        if target.is_tab() {
            Status::Tab
        } else {
            Status::Window
        }
    }
}

#[test]
fn selected_commands_never_fall_back_to_an_arbitrary_window() {
    use WindowAction::*;
    let mut s = Selection::default();
    for command in [
        SelectWindow,
        SelectTab,
        Minimize,
        Restore,
        ZoomIn,
        ZoomOut,
        ZoomReset,
    ] {
        assert_eq!(s.apply(command, None, false), Status::Miss);
        assert_eq!(s.apply(command, Some((0, 0)), true), Status::Preview);
    }
    assert_eq!(s.apply(Clear, None, false), Status::Off);
}
