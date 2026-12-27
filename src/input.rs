use crate::{
    commands::{Command, WindowAction},
    gestures::{Action, Bounds},
    motion::{Point, Pointer, TICK},
    window::{Selection, Status},
};
use anyhow::Result;
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Mouse, Settings};
use std::{
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    time::Instant,
};

enum Event {
    Frame(Vec<Action>, u8),
    Voice(Command),
    Window(WindowAction, Option<Point>, SyncSender<Status>),
    Release,
}

pub struct Desktop {
    tx: SyncSender<Event>,
    pub smoothing: u8,
}

struct Output {
    device: Option<Enigo>,
    held: bool,
    pointer: Pointer,
}

impl Desktop {
    /// The input thread keeps moving while the camera and models are busy.
    /// A rendezvous channel preserves button order without queuing old frames.
    pub fn run(dry_run: bool, track: impl FnOnce(Self) -> Result<()>) -> Result<()> {
        let device = if dry_run {
            None
        } else {
            Some(Enigo::new(&Settings::default())?)
        };
        let mut output = Output {
            device,
            held: false,
            pointer: Pointer::default(),
        };
        let (tx, rx) = mpsc::sync_channel(0);
        std::thread::scope(|scope| {
            let worker = std::thread::Builder::new()
                .name("pointer".into())
                .spawn_scoped(scope, move || output.run(rx))?;
            let result = track(Self { tx, smoothing: 0 });
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("Pointer thread stopped"))??;
            result
        })
    }

    fn send(&self, event: Event) -> Result<()> {
        self.tx
            .send(event)
            .map_err(|_| anyhow::anyhow!("Pointer thread stopped"))
    }

    pub fn apply(&mut self, actions: Vec<Action>, paused: &mut bool) -> Result<()> {
        if actions.contains(&Action::TogglePause) {
            *paused = !*paused;
            return self.send(Event::Release);
        }
        if *paused {
            return self.send(Event::Release);
        }
        self.send(Event::Frame(actions, self.smoothing))
    }

    pub fn command(&self, command: Command, paused: &mut bool) -> Result<()> {
        if command == Command::Pause {
            *paused = true;
            return self.send(Event::Release);
        }
        if !*paused {
            self.send(Event::Voice(command))?;
        }
        Ok(())
    }

    pub fn window(&self, action: WindowAction, point: Option<Point>) -> Result<Status> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send(Event::Window(action, point, tx))?;
        Ok(rx.recv()?)
    }
}

impl Output {
    fn run(&mut self, rx: Receiver<Event>) -> Result<()> {
        let mut selection = Selection::default();
        loop {
            let event = if self.pointer.moving() {
                match rx.recv_timeout(TICK) {
                    Ok(event) => event,
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some((x, y)) = self.pointer.step(Instant::now())
                            && let Some(mouse) = &mut self.device
                        {
                            move_pointer(mouse, x, y)?;
                        }
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else if let Ok(event) = rx.recv() {
                event
            } else {
                break;
            };
            match event {
                Event::Frame(actions, smoothing) => self.apply(actions, smoothing)?,
                Event::Voice(command) => self.command(command)?,
                Event::Window(action, point, reply) => {
                    self.release()?;
                    let status = selection.apply(action, point, self.device.is_none());
                    if matches!(status, Status::Window | Status::Tab)
                        && let Some(mouse) = &mut self.device
                    {
                        zoom(mouse, action)?;
                    }
                    let _ = reply.send(status);
                }
                Event::Release => self.release()?,
            }
        }
        self.release()
    }

    fn apply(&mut self, actions: Vec<Action>, smoothing: u8) -> Result<()> {
        if !actions.iter().any(|a| matches!(a, Action::Move(..))) {
            self.pointer = Pointer::default();
        }
        for action in actions {
            if let Action::Move(x, y) = action {
                if let Some((x, y)) = self.pointer.target((x, y), Instant::now(), smoothing)
                    && let Some(mouse) = &mut self.device
                {
                    move_pointer(mouse, x, y)?;
                }
                continue;
            }
            let Some(mouse) = &mut self.device else {
                continue;
            };
            match action {
                Action::LeftUp => self.release()?,
                Action::LeftClick => mouse.button(Button::Left, Direction::Click)?,
                Action::LeftDown => {
                    mouse.button(Button::Left, Direction::Press)?;
                    self.held = true;
                }
                Action::RightClick => mouse.button(Button::Right, Direction::Click)?,
                Action::Scroll(n) => mouse.scroll(n, Axis::Vertical)?,
                Action::ZoomIn => zoom(mouse, WindowAction::ZoomIn)?,
                Action::ZoomOut => zoom(mouse, WindowAction::ZoomOut)?,
                Action::TogglePause | Action::Move(..) => unreachable!(),
            }
        }
        Ok(())
    }

    fn release(&mut self) -> Result<()> {
        self.pointer = Pointer::default();
        if self.held
            && let Some(mouse) = &mut self.device
        {
            mouse.button(Button::Left, Direction::Release)?;
            self.held = false;
        }
        Ok(())
    }
}

fn zoom(mouse: &mut Enigo, action: WindowAction) -> Result<()> {
    use enigo::{Key, Keyboard};
    #[cfg(windows)]
    let (modifier, plus, minus) = (Key::Control, Key::OEMPlus, Key::OEMMinus);
    #[cfg(target_os = "macos")]
    let (modifier, plus, minus) = (Key::Meta, Key::Unicode('='), Key::Unicode('-'));
    let key = match action {
        WindowAction::ZoomIn => plus,
        WindowAction::ZoomOut => minus,
        WindowAction::ZoomReset => Key::Unicode('0'),
        _ => return Ok(()),
    };
    mouse.key(modifier, Direction::Press)?;
    let result = mouse.key(key, Direction::Click);
    let release = mouse.key(modifier, Direction::Release);
    result?;
    Ok(release?)
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

#[test]
fn stopping_or_clicking_during_motion_cancels_remaining_steps() -> Result<()> {
    let mut output = Output {
        device: None,
        held: false,
        pointer: Pointer::default(),
    };
    for action in [
        vec![],
        vec![Action::LeftClick],
        vec![Action::RightClick],
        vec![Action::LeftUp],
    ] {
        let start = Instant::now();
        output.pointer.target((50, 50), start, 70);
        output.pointer.target((90, 30), start + TICK * 25, 70);
        assert!(output.pointer.moving());
        output.apply(action, 70)?;
        assert!(!output.pointer.moving());
    }
    Ok(())
}

#[test]
fn input_thread_handles_pause_and_exits_on_tracking_error() {
    let result = Desktop::run(true, |mut desktop| {
        desktop.smoothing = 70;
        let mut paused = false;
        desktop.apply(vec![Action::Move(10, 10)], &mut paused)?;
        desktop.apply(vec![Action::TogglePause], &mut paused)?;
        assert!(paused);
        desktop.apply(vec![Action::TogglePause], &mut paused)?;
        assert!(!paused);
        desktop.command(Command::Pause, &mut paused)?;
        assert!(paused);
        anyhow::bail!("camera disconnected")
    });
    assert_eq!(result.unwrap_err().to_string(), "camera disconnected");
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

impl Output {
    fn command(&mut self, command: Command) -> Result<()> {
        use crate::commands::Command::*;
        use enigo::{Key, Keyboard};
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
            Pause | Window(_) => {}
        }
        Ok(())
    }
}
