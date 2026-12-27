use crate::gestures::{Action, Bounds};
use anyhow::Result;
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Mouse, Settings};
use std::time::{Duration, Instant};

type Point = (i32, i32);

struct Motion {
    from: Point,
    to: Point,
    start: Instant,
    duration: Duration,
}

impl Motion {
    fn at(&self, now: Instant) -> Point {
        let t =
            (now.duration_since(self.start).as_secs_f64() / self.duration.as_secs_f64()).min(1.);
        let mix = |a: i32, b: i32| (a as f64 + (b as f64 - a as f64) * t).round() as i32;
        (mix(self.from.0, self.to.0), mix(self.from.1, self.to.1))
    }
}

#[test]
fn motion_stays_between_observed_points_and_stops_at_the_target() {
    let start = Instant::now();
    let m = Motion {
        from: (-100, 200),
        to: (100, 0),
        start,
        duration: Duration::from_millis(20),
    };
    for i in 0..=10 {
        assert_eq!(
            m.at(start + Duration::from_millis(i * 2)),
            (-100 + 20 * i as i32, 200 - 20 * i as i32)
        );
    }
    assert_eq!(m.at(start + Duration::from_secs(1)), m.to);
}

pub struct Desktop {
    device: Option<Enigo>,
    held: bool,
    position: Option<(Point, Instant)>,
    motion: Option<Motion>,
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
            position: None,
            motion: None,
        })
    }

    pub fn apply(&mut self, actions: Vec<Action>, paused: &mut bool) -> Result<()> {
        if !actions.iter().any(|a| matches!(a, Action::Move(..))) {
            self.position = None;
            self.motion = None;
        }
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
                Action::Move(x, y) => {
                    let now = Instant::now();
                    let to = (x, y);
                    if let Some((from, previous)) = self.position
                        && from != to
                        && now.duration_since(previous) < Duration::from_millis(100)
                    {
                        let duration = (now.duration_since(previous) / 2)
                            .clamp(Duration::from_millis(2), Duration::from_millis(6));
                        let from = (from.0.midpoint(x), from.1.midpoint(y));
                        move_pointer(mouse, from.0, from.1)?;
                        self.motion = Some(Motion {
                            from,
                            to,
                            start: now,
                            duration,
                        });
                    } else {
                        self.motion = None;
                        move_pointer(mouse, x, y)?;
                    }
                    self.position = Some((to, now));
                }
                Action::LeftClick => mouse.button(Button::Left, Direction::Click)?,
                Action::LeftDown => {
                    mouse.button(Button::Left, Direction::Press)?;
                    self.held = true;
                }
                Action::RightClick => mouse.button(Button::Right, Direction::Click)?,
                Action::Scroll(n) => mouse.scroll(n, Axis::Vertical)?,
                Action::ZoomIn | Action::ZoomOut => {
                    use enigo::{Key, Keyboard};
                    #[cfg(windows)]
                    let (modifier, plus, minus) = (Key::Control, Key::OEMPlus, Key::OEMMinus);
                    #[cfg(target_os = "macos")]
                    let (modifier, plus, minus) = (Key::Meta, Key::Unicode('='), Key::Unicode('-'));
                    let key = if action == Action::ZoomIn {
                        plus
                    } else {
                        minus
                    };
                    mouse.key(modifier, Direction::Press)?;
                    let result = mouse.key(key, Direction::Click);
                    let release = mouse.key(modifier, Direction::Release);
                    result?;
                    release?;
                }
                Action::TogglePause => unreachable!(),
            }
        }
        Ok(())
    }

    pub fn moving(&self) -> bool {
        self.motion.is_some()
    }

    pub fn advance(&mut self, finish: bool) -> Result<()> {
        if let (Some(m), Some(mouse)) = (&self.motion, &mut self.device) {
            let (x, y) = if finish { m.to } else { m.at(Instant::now()) };
            move_pointer(mouse, x, y)?;
            if (x, y) == m.to {
                self.motion = None;
            }
        }
        Ok(())
    }

    pub fn release(&mut self) -> Result<()> {
        self.motion = None;
        self.position = None;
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
