use crate::gestures::{Action, Bounds};
use anyhow::Result;
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Mouse, Settings};

pub struct Desktop {
    device: Option<Enigo>,
    held: bool,
}

impl Desktop {
    pub fn new(dry_run: bool) -> Result<Self> {
        let device = if dry_run {
            None
        } else {
            Some(Enigo::new(&Settings::default())?)
        };
        Ok(Self {
            device,
            held: false,
        })
    }

    pub fn apply(&mut self, actions: Vec<Action>, paused: &mut bool) -> Result<()> {
        for action in actions {
            if action == Action::TogglePause {
                self.release()?;
                *paused = !*paused;
                continue;
            }
            let Some(mouse) = &mut self.device else {
                continue;
            };
            match action {
                Action::LeftUp => self.release()?,
                _ if *paused => continue,
                Action::Move(x, y) => move_pointer(mouse, x, y)?,
                Action::LeftClick => mouse.button(Button::Left, Direction::Click)?,
                Action::LeftDown => {
                    mouse.button(Button::Left, Direction::Press)?;
                    self.held = true;
                }
                Action::RightClick => mouse.button(Button::Right, Direction::Click)?,
                Action::Scroll(n) => mouse.scroll(n, Axis::Vertical)?,
                Action::TogglePause => unreachable!(),
            }
        }
        Ok(())
    }

    pub fn release(&mut self) -> Result<()> {
        if self.held
            && let Some(mouse) = &mut self.device
        {
            mouse.button(Button::Left, Direction::Release)?;
            self.held = false;
        }
        Ok(())
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

#[cfg(windows)]
pub fn bounds() -> Bounds {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    // These metrics are physical pixels for a per-monitor DPI-aware process.
    unsafe {
        Bounds {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}

#[cfg(target_os = "macos")]
pub fn bounds() -> Bounds {
    use core_graphics::display::CGDisplay;
    let mut low = [0, 0];
    let mut high = [0, 0];
    for id in CGDisplay::active_displays().unwrap_or_else(|_| vec![CGDisplay::main().id]) {
        let rect = CGDisplay::new(id).bounds();
        low[0] = low[0].min(rect.origin.x as i32);
        low[1] = low[1].min(rect.origin.y as i32);
        high[0] = high[0].max((rect.origin.x + rect.size.width) as i32);
        high[1] = high[1].max((rect.origin.y + rect.size.height) as i32);
    }
    Bounds {
        x: low[0],
        y: low[1],
        width: high[0] - low[0],
        height: high[1] - low[1],
    }
}

fn move_pointer(mouse: &mut Enigo, x: i32, y: i32) -> Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CMONITORS, SetCursorPos,
        };
        // Enigo scales absolute coordinates against the primary monitor on Windows.
        if unsafe { GetSystemMetrics(SM_CMONITORS) } > 1 {
            if unsafe { SetCursorPos(x, y) } == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            return Ok(());
        }
    }
    Ok(mouse.move_mouse(x, y, Coordinate::Abs)?)
}

impl Desktop {
    pub fn command(&mut self, command: crate::commands::Command, paused: &mut bool) -> Result<()> {
        use crate::commands::Command::*;
        use enigo::{Key, Keyboard};
        if command == Pause {
            self.release()?;
            *paused = true;
        }
        if *paused {
            return Ok(());
        }
        let Some(input) = &mut self.device else {
            return Ok(());
        };
        let mut chord = |modifier, key| -> Result<()> {
            input.key(modifier, Direction::Press)?;
            let action = input.key(key, Direction::Click);
            let release = input.key(modifier, Direction::Release);
            action?;
            Ok(release?)
        };
        #[cfg(windows)]
        let (modifier, switch, close) = (Key::Control, Key::Alt, (Key::Alt, Key::F4));
        #[cfg(target_os = "macos")]
        let (modifier, switch, close) = (Key::Meta, Key::Meta, (Key::Meta, Key::Unicode('w')));
        match command {
            Copy => chord(modifier, Key::Unicode('c'))?,
            Paste => chord(modifier, Key::Unicode('v'))?,
            Undo => chord(modifier, Key::Unicode('z'))?,
            SwitchWindow => chord(switch, Key::Tab)?,
            CloseWindow => chord(close.0, close.1)?,
            ScrollUp => input.scroll(-3, Axis::Vertical)?,
            ScrollDown => input.scroll(3, Axis::Vertical)?,
            PressEnter => input.key(Key::Return, Direction::Click)?,
            Mute => input.key(Key::VolumeMute, Direction::Click)?,
            Type(text) => input.text(&text)?,
            Pause => {}
        }
        Ok(())
    }
}
