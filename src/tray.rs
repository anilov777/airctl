use crate::hud::{Hud, Shared};
use anyhow::Result;
use eframe::{EframeWinitApplication, UserEvent, egui};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::Instant,
};
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem},
};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    window::WindowId,
};

#[derive(Clone, Copy)]
pub enum Control {
    Pause,
    Reload,
}

#[derive(Clone)]
pub struct Wake(EventLoopProxy<UserEvent>);

fn tray_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("tray")
}

impl Wake {
    pub fn notify(&self) {
        let _ = self.0.send_event(UserEvent::RequestRepaint {
            viewport_id: tray_id(),
            when: Instant::now(),
            cumulative_pass_nr: 0,
        });
    }
}

struct MenuBar {
    _icon: TrayIcon,
    pause: MenuItem,
    status: MenuItem,
}

fn icon() -> Result<Icon> {
    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32_i32 {
        for x in 0..32_i32 {
            let r = (x - 16).pow(2) + (y - 16).pow(2);
            let pixel = if r > 235 {
                [0, 0, 0, 0]
            } else if r < 18 || ((92..=140).contains(&r) && (x - 16).abs().min((y - 16).abs()) > 1)
            {
                [75, 236, 181, 255]
            } else {
                [15, 21, 30, 255]
            };
            rgba.extend(pixel);
        }
    }
    Ok(Icon::from_rgba(rgba, 32, 32)?)
}

impl MenuBar {
    fn create() -> Result<Self> {
        let status = MenuItem::new("Starting camera", false, None);
        let pause = MenuItem::with_id("pause", "Pause Tracking", true, None);
        let hud = MenuItem::with_id("hud", "Toggle HUD Overlay", true, None);
        let reload = MenuItem::with_id("reload", "Reload Config", true, None);
        let quit = MenuItem::with_id("quit", "Quit", true, None);
        let menu = Menu::with_items(&[&status, &pause, &hud, &reload, &quit])?;
        let icon = TrayIconBuilder::new()
            .with_icon(icon()?)
            .with_tooltip("airctl")
            .with_menu(Box::new(menu))
            .build()?;
        Ok(Self {
            _icon: icon,
            pause,
            status,
        })
    }
}

struct App {
    gui: EframeWinitApplication<'static>,
    window: Option<WindowId>,
    started: bool,
    menu: Option<MenuBar>,
    events: Receiver<MenuEvent>,
    control: Sender<Control>,
    stop: Arc<AtomicBool>,
    view: Shared,
    error: Option<anyhow::Error>,
}

impl App {
    fn show(&mut self, el: &ActiveEventLoop, visible: bool) {
        let mut view = self.view.lock().unwrap();
        view.visible = visible;
        if !visible {
            view.frame = None;
            view.adjusting = false;
        }
        drop(view);
        // Don't allocate an OpenGL window until the first preview request.
        if visible && !self.started {
            self.started = true;
            self.gui.resumed(el);
        } else if let Some(id) = self.window {
            // Hidden windows may never receive an OS redraw request.
            self.gui.window_event(el, id, WindowEvent::RedrawRequested);
        }
    }

    fn sync(&mut self, el: &ActiveEventLoop) {
        while let Ok(event) = self.events.try_recv() {
            match event.id.as_ref() {
                "pause" => {
                    let _ = self.control.send(Control::Pause);
                }
                "reload" => {
                    let _ = self.control.send(Control::Reload);
                }
                "hud" => {
                    let visible = self.view.lock().unwrap().visible;
                    self.show(el, !visible);
                }
                "quit" => self.stop.store(true, Ordering::Release),
                _ => {}
            }
        }
        if self.stop.load(Ordering::Acquire) {
            el.exit();
            return;
        }
        let view = self.view.lock().unwrap();
        if let Some(menu) = &self.menu {
            let label = if view.paused {
                "Resume Tracking"
            } else {
                "Pause Tracking"
            };
            if menu.pause.text() != label {
                menu.pause.set_text(label);
            }
            let status = if !view.notice.is_empty() {
                view.notice.as_str()
            } else if view.paused {
                "Paused"
            } else if view.dry_run {
                "Preview only"
            } else {
                "Tracking"
            };
            if menu.status.text() != status {
                menu.status.set_text(status);
            }
        }
        let visible = view.visible;
        drop(view);
        if visible && let Some(id) = self.window {
            self.gui.window_event(el, id, WindowEvent::RedrawRequested);
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.menu.is_none() {
            match MenuBar::create() {
                Ok(menu) => self.menu = Some(menu),
                Err(e) => {
                    self.error = Some(e);
                    el.exit();
                    return;
                }
            }
        }
        let visible = self.view.lock().unwrap().visible;
        if visible {
            self.show(el, true);
        }
        self.sync(el);
    }
    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        self.window = Some(id);
        if matches!(event, WindowEvent::CloseRequested) {
            self.show(el, false);
        } else if self.started {
            self.gui.window_event(el, id, event);
        }
    }
    fn user_event(&mut self, el: &ActiveEventLoop, event: UserEvent) {
        if matches!(event,UserEvent::RequestRepaint{viewport_id,..} if viewport_id==tray_id()) {
            self.sync(el);
        } else if self.started && self.view.lock().unwrap().visible {
            self.gui.user_event(el, event);
        }
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.started && self.view.lock().unwrap().visible {
            self.gui.about_to_wait(el);
        } else {
            // A hidden window may never paint the last queued redraw. Wait for a
            // tray or tracking event instead of polling for that paint forever.
            el.set_control_flow(ControlFlow::Wait);
        }
    }
    fn exiting(&mut self, el: &ActiveEventLoop) {
        self.stop.store(true, Ordering::Release);
        if self.started {
            self.gui.exiting(el);
        }
    }
}

pub fn run(
    view: Shared,
    worker: impl FnOnce(Receiver<Control>, Wake, Arc<AtomicBool>) -> Result<()> + Send + 'static,
) -> Result<()> {
    let mut builder = EventLoop::<UserEvent>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        builder
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_activate_ignoring_other_apps(false);
    }
    let event_loop = builder.build()?;
    let wake = Wake(event_loop.create_proxy());
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, events) = mpsc::channel();
    let menu_wake = wake.clone();
    MenuEvent::set_event_handler(Some(move |event| {
        let _ = tx.send(event);
        menu_wake.notify();
    }));
    let quit = stop.clone();
    let signal = wake.clone();
    ctrlc::set_handler(move || {
        quit.store(true, Ordering::Release);
        signal.notify();
    })?;
    let options = eframe::NativeOptions {
        persist_window: false,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([920., 810.])
            .with_min_inner_size([360., 300.])
            .with_always_on_top()
            .with_active(false),
        ..Default::default()
    };
    let shared = view.clone();
    let gui = eframe::create_native(
        "airctl",
        options,
        Box::new(move |_| {
            Ok(Box::new(Hud {
                view: shared,
                texture: None,
                last: None,
                shown: true,
                rate: Default::default(),
                guide: false,
            }))
        }),
        &event_loop,
    );
    let (control, rx) = mpsc::channel();
    let mut app = App {
        gui,
        window: None,
        started: false,
        menu: None,
        events,
        control,
        stop: stop.clone(),
        view,
        error: None,
    };
    let stopped = stop.clone();
    let handle = std::thread::Builder::new()
        .name("tracking".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                worker(rx, wake.clone(), stopped.clone())
            }));
            stopped.store(true, Ordering::Release);
            wake.notify();
            result.unwrap_or_else(|_| Err(anyhow::anyhow!("Tracking stopped unexpectedly")))
        })?;
    let result = event_loop.run_app(&mut app);
    stop.store(true, Ordering::Release);
    let tracking = handle
        .join()
        .map_err(|_| anyhow::anyhow!("Cannot stop tracking"))?;
    if let Some(err) = app.error {
        return Err(err);
    }
    result?;
    tracking
}
