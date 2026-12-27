use crate::{
    config::Config,
    framing::Corners,
    gestures::{Finger, GestureConfig, Hand},
    vision::Observation,
    window::Status,
};
use eframe::egui::{self, Color32, RichText, TextureHandle, TextureOptions, pos2};
use std::sync::{Arc, Mutex};

pub struct Preview {
    pub rgb: image::RgbImage,
    pub observed: Observation,
    pub pending_tap: Option<Finger>,
    pub selected: Status,
    pub corners: Option<Corners>,
    pub gesture: &'static str,
    pub voice: &'static str,
    pub last: &'static str,
}

#[derive(Default)]
pub struct View {
    pub frame: Option<Preview>,
    pub notice: String,
    pub visible: bool,
    pub paused: bool,
    pub dry_run: bool,
    pub two_hands: bool,
    pub finger_steering: bool,
    pub clear_selection: bool,
    pub controls: GestureConfig,
    pub adjusting: bool,
}

impl View {
    pub fn configure(&mut self, config: &Config) {
        self.controls = config.gestures;
        self.finger_steering = config.finger_steering && !config.gestures.palm_cursor;
    }
}

pub type Shared = Arc<Mutex<View>>;

pub struct Hud {
    pub view: Shared,
    pub texture: Option<TextureHandle>,
    pub last: Option<Preview>,
    pub shown: bool,
    pub rate: Rate,
    pub guide: bool,
}

#[derive(Default)]
pub struct Rate {
    start: Option<std::time::Instant>,
    count: u32,
    fps: Option<f32>,
}

impl Rate {
    fn frame(&mut self, now: std::time::Instant) {
        let Some(start) = self.start else {
            self.start = Some(now);
            return;
        };
        self.count += 1;
        let elapsed = now.duration_since(start).as_secs_f32();
        if elapsed >= 1. {
            self.fps = Some(self.count as f32 / elapsed);
            self.start = Some(now);
            self.count = 0;
        }
    }
}

#[test]
fn rate_counts_new_frames_only() {
    let mut rate = Rate::default();
    let start = std::time::Instant::now();
    for n in 0..=20 {
        rate.frame(start + std::time::Duration::from_millis(50 * n));
    }
    assert_eq!(rate.fps, Some(20.));
}

const MINT: Color32 = Color32::from_rgb(75, 236, 181);
const GOLD: Color32 = Color32::from_rgb(255, 198, 92);

#[test]
fn preview_shows_the_correct_button_and_can_turn_taps_off() {
    use eframe::App;
    use egui::{Event, PointerButton, RawInput, Rect, Shape};
    let ctx = egui::Context::default();
    let view = Arc::new(Mutex::new(View {
        visible: true,
        dry_run: true,
        ..Default::default()
    }));
    let mut hud = Hud {
        view: view.clone(),
        texture: None,
        last: None,
        shown: true,
        rate: Rate::default(),
        guide: false,
    };
    let mut draw = |events| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(920., 810.),
            )),
            events,
            ..Default::default()
        };
        let frame = ctx.run(input, |ctx| {
            hud.update(ctx, &mut eframe::Frame::_new_kittest())
        });
        frame
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                Shape::Text(t) => Some((
                    t.galley.text().to_owned(),
                    t.visual_bounding_rect().center(),
                )),
                _ => None,
            })
            .collect::<std::collections::HashMap<_, _>>()
    };
    for (finger, key) in [(Finger::Index, "L"), (Finger::Middle, "R")] {
        view.lock().unwrap().frame = Some(Preview {
            rgb: image::RgbImage::new(64, 48),
            observed: Observation {
                hand: Some([[0.5, 0.5, 0.]; 21]),
                ..Default::default()
            },
            pending_tap: Some(finger),
            selected: Status::Off,
            corners: None,
            gesture: "Tap",
            voice: "Off",
            last: "None",
        });
        assert!(draw(vec![]).contains_key(key));
    }
    for label in ["Finger steering", "Sensitivity", "Air taps", "Done"] {
        let pos = draw(vec![])[label];
        for pressed in [true, false] {
            draw(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ]);
        }
    }
    let view = view.lock().unwrap();
    assert!(view.finger_steering && !view.adjusting && !view.controls.air_taps);
}

fn skeleton(ui: &egui::Ui, rect: egui::Rect, points: &Hand, color: Color32) {
    let p = points.map(|[x, y, _]| {
        pos2(
            rect.right() - rect.width() * x,
            rect.top() + rect.height() * y,
        )
    });
    let pen = ui.painter_at(rect);
    for finger in [1, 5, 9, 13, 17] {
        let base = match finger {
            1 | 5 => 0,
            n => n - 4,
        };
        pen.line_segment([p[base], p[finger]], (2., color));
        for i in finger..finger + 3 {
            pen.line_segment([p[i], p[i + 1]], (2., color));
        }
    }
    pen.line_segment([p[17], p[0]], (2., color));
    for point in p {
        pen.circle_filled(point, 3.6, Color32::from_gray(15));
        pen.circle_filled(point, 2.6, color);
    }
}

impl eframe::App for Hud {
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let (new, visible, paused, dry_run, notice) = {
            let mut view = self.view.lock().unwrap();
            (
                view.frame.take(),
                view.visible,
                view.paused,
                view.dry_run,
                view.notice.clone(),
            )
        };
        // Each viewport command requests another repaint, even while hidden.
        if self.shown != visible {
            self.shown = visible;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(visible));
        }
        if !visible || (new.is_none() && notice.starts_with("Camera unavailable")) {
            self.rate = Rate::default();
            self.texture = None;
            self.last = None;
        }
        if !visible {
            return;
        }
        if let Some(frame) = new {
            self.rate.frame(std::time::Instant::now());
            let size = [frame.rgb.width() as usize, frame.rgb.height() as usize];
            let pixels = egui::ColorImage::from_rgb(size, &frame.rgb);
            if let Some(tex) = &mut self.texture {
                tex.set(pixels, TextureOptions::LINEAR);
            } else {
                self.texture = Some(ctx.load_texture("camera", pixels, TextureOptions::LINEAR));
            }
            self.last = Some(frame);
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .inner_margin(14)
                    .fill(Color32::from_rgb(15, 21, 30)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.heading(RichText::new("airctl").strong().color(Color32::WHITE));
                    if let Some(fps) = self.rate.fps {
                        ui.monospace(format!("{fps:.0} FPS"));
                    }
                    ui.toggle_value(&mut self.guide, "Gestures");
                    let mut view = self.view.lock().unwrap();
                    ui.toggle_value(&mut view.two_hands, "Two-hand zoom")
                        .on_hover_text("Automatically detect two pinches moving apart or together");
                    ui.toggle_value(&mut view.finger_steering, "Finger steering")
                        .on_hover_text("Tilt your index finger to move. Return to your resting pose to stop.");
                    ui.toggle_value(&mut view.adjusting, "Sensitivity")
                        .on_hover_text("Adjust speed, smoothing and air taps with your mouse");
                    let status = if view.adjusting {
                        "ADJUSTING"
                    } else if paused {
                        "PAUSED"
                    } else if dry_run {
                        "PREVIEW ONLY"
                    } else {
                        "TRACKING"
                    };
                    ui.label(RichText::new(status).strong().color(if paused {
                        GOLD
                    } else {
                        MINT
                    }));
                });
                {
                    let mut view = self.view.lock().unwrap();
                    if view.adjusting {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Speed");
                            ui.add(egui::Slider::new(&mut view.controls.sensitivity, 0.1..=5.0)
                                .step_by(0.05).fixed_decimals(2).suffix("×"));
                            ui.label("Direct");
                            ui.add(egui::Slider::new(&mut view.controls.smoothing, 0..=100).suffix("%"))
                                .on_hover_text("Lower for a faster response. Raise for smaller, steadier steps.");
                            ui.label("Smooth");
                            ui.checkbox(&mut view.controls.air_taps, "Air taps");
                            if ui.button("Reset").clicked() {
                                let defaults = GestureConfig::default();
                                view.controls.sensitivity = defaults.sensitivity;
                                view.controls.smoothing = defaults.smoothing;
                                view.controls.air_taps = defaults.air_taps;
                            }
                            if ui.button("Done").clicked() {
                                view.adjusting = false;
                            }
                        });
                        ui.label("Tracking paused while adjusting. Choose Done to try your settings.");
                    }
                }
                let selected = self.last.as_ref().map_or(Status::Off, |f| f.selected);
                if selected != Status::Off {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(GOLD, selected.label());
                        if ui.button("Clear selection").clicked() {
                            self.view.lock().unwrap().clear_selection = true;
                        }
                    });
                }
                if selected.framing() {
                    ui.label("Make a box with thumb and index or both hands. Smaller zooms in. Bigger zooms out.");
                } else if self.view.lock().unwrap().finger_steering {
                    ui.label("Start with your index slightly bent. Tilt to steer. Raise your middle finger to stop.");
                } else if self.view.lock().unwrap().two_hands {
                    ui.label("Pinch thumb and index on both hands. Spread to zoom in, bring together to zoom out. Release to stop.");
                }
                if self.guide {
                    ui.label("Say “select this window” or “select this tab”, then “minimize the selected app” or “clear selection”.");
                    if self.view.lock().unwrap().controls.air_taps {
                        ui.label("Hold two fingers up. Dip and lift your index for left click or your middle finger for right click.");
                    }
                    ui.label("Point to move  •  Pinch thumb and index to click or drag  •  Pinch thumb and middle to right-click");
                    ui.label("Move a V up or down to scroll  •  Hold a fist for 1.5 s to pause or resume");
                }
                if !notice.is_empty() {
                    ui.colored_label(GOLD, notice);
                }
                ui.add_space(6.);
                let (Some(frame), Some(tex)) = (&self.last, &self.texture) else {
                    ui.label("Waiting for the camera");
                    return;
                };
                let area = ui.available_size();
                let size = tex.size_vec2();
                let scale = (area.x / size.x).min((area.y - 64.).max(40.) / size.y);
                let (rect, _) = ui.allocate_exact_size(size * scale, egui::Sense::hover());
                ui.painter().image(
                    tex.id(),
                    rect,
                    egui::Rect::from_min_max(pos2(1., 0.), pos2(0., 1.)),
                    Color32::WHITE,
                );
                if let Some(hand) = &frame.observed.other_hand {
                    skeleton(ui, rect, hand, GOLD);
                }
                if let Some(corners) = frame.corners {
                    let [a, b] = corners.map(|[x,y]| pos2(rect.right()-rect.width()*x, rect.top()+rect.height()*y));
                    ui.painter_at(rect).rect_stroke(egui::Rect::from_two_pos(a, b), 4., (2., GOLD), egui::StrokeKind::Inside);
                }
                if let Some(hand) = &frame.observed.hand {
                    skeleton(ui, rect, hand, MINT);
                    let tip = hand[frame.pending_tap.map_or(8, Finger::tip)];
                    let center = pos2(rect.right()-rect.width()*tip[0],rect.top()+rect.height()*tip[1]);
                    let pen = ui.painter_at(rect);
                    if let Some(finger) = frame.pending_tap {
                        let (key, color) = match finger {
                            Finger::Index => ("L", MINT),
                            Finger::Middle => ("R", GOLD),
                        };
                        pen.circle_stroke(center, 15., (2.5, color));
                        let offset = egui::vec2(
                            if center.x + 28. > rect.right() { -17. } else { 17. },
                            if center.y - 28. < rect.top() { 17. } else { -17. },
                        );
                        let badge = center + offset;
                        pen.circle_filled(badge, 10., color);
                        pen.text(badge, egui::Align2::CENTER_CENTER, key, egui::FontId::monospace(14.), Color32::BLACK);
                    } else {
                        pen.circle_stroke(center, 10., (2., Color32::WHITE));
                    }
                }
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    ui.label("Hand action");
                    ui.colored_label(MINT, frame.gesture);
                    ui.add_space(14.);
                    ui.label("Voice");
                    ui.colored_label(MINT, frame.voice);
                });
                ui.horizontal(|ui| {
                    ui.label("Last command");
                    ui.label(frame.last);
                });
            });
    }
}
