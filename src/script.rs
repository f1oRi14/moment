//! Only in debug builds: drives the real window from a text file, to check it
//! without using the mouse. MOMENT_SCRIPT names the file. One order per line:
//! wait MS / click X Y / move X Y / drag X1 Y1 X2 Y2 /
//! middle X1 Y1 X2 Y2 (a drag with the wheel button) / wheel X Y DELTA /
//! key TEXT / hover (files over the window) / notice VERSION (there is an update) /
//! shot FILE / quit

use std::{collections::VecDeque, time::Duration};

use slint::{
    ComponentHandle, LogicalPosition, SharedString, Timer,
    platform::{Key, PointerEventButton, WindowEvent},
    winit_030::{WinitWindowAccessor, winit},
};

use crate::MainWindow;

/// Images the window got, to see whether playback skips any.
pub static IMAGES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn start(window: &MainWindow) {
    let Some(script) = std::env::var_os("MOMENT_SCRIPT") else {
        return;
    };
    // Off the screen, so it does not get in the way.
    window.window().with_winit_window(|window| {
        window.set_outer_position(winit::dpi::PhysicalPosition::new(-4000, 100));
    });
    let text = std::fs::read_to_string(script).expect("the script can be read");
    let mut steps = VecDeque::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        if words[0] == "drag" || words[0] == "middle" {
            let end = if words[0] == "drag" { "" } else { "-middle" };
            let n: Vec<f32> = words[1..].iter().map(|w| w.parse().unwrap()).collect();
            steps.push_back(vec![
                format!("down{end}"),
                words[1].clone(),
                words[2].clone(),
            ]);
            for step in 1..=12 {
                let part = step as f32 / 12.0;
                let x = n[0] + (n[2] - n[0]) * part;
                let y = n[1] + (n[3] - n[1]) * part;
                steps.push_back(vec!["move".into(), x.to_string(), y.to_string()]);
            }
            steps.push_back(vec![format!("up{end}"), words[3].clone(), words[4].clone()]);
        } else {
            steps.push_back(words);
        }
    }
    next(window.as_weak(), steps);
}

fn next(window: slint::Weak<MainWindow>, mut steps: VecDeque<Vec<String>>) {
    let (Some(step), Some(main)) = (steps.pop_front(), window.upgrade()) else {
        return;
    };
    let number = |index: usize| step[index].parse::<f32>().unwrap();
    let target = main.window();
    let mut delay = 30;
    match step[0].as_str() {
        "wait" => delay = number(1) as u64,
        "move" | "down" | "up" | "down-middle" | "up-middle" | "click" | "wheel" => {
            let position = LogicalPosition::new(number(1), number(2));
            let button = if step[0].ends_with("-middle") {
                PointerEventButton::Middle
            } else {
                PointerEventButton::Left
            };
            target.dispatch_event(WindowEvent::PointerMoved { position });
            if step[0] == "wheel" {
                target.dispatch_event(WindowEvent::PointerScrolled {
                    position,
                    delta_x: 0.0,
                    delta_y: number(3),
                });
            }
            if matches!(step[0].as_str(), "down" | "down-middle" | "click") {
                target.dispatch_event(WindowEvent::PointerPressed { position, button });
            }
            if matches!(step[0].as_str(), "up" | "up-middle" | "click") {
                target.dispatch_event(WindowEvent::PointerReleased { position, button });
            }
        }
        "key" => {
            let mut keys: Vec<SharedString> = Vec::new();
            for name in step[1].split('+') {
                keys.push(match name {
                    "ctrl" => Key::Control.into(),
                    "shift" => Key::Shift.into(),
                    "left" => Key::LeftArrow.into(),
                    "right" => Key::RightArrow.into(),
                    "delete" => Key::Delete.into(),
                    "escape" => Key::Escape.into(),
                    "enter" => Key::Return.into(),
                    "space" => " ".into(),
                    text => text.into(),
                });
            }
            for text in keys.iter().cloned() {
                target.dispatch_event(WindowEvent::KeyPressed { text });
            }
            for text in keys.into_iter().rev() {
                target.dispatch_event(WindowEvent::KeyReleased { text });
            }
        }
        "shot" => {
            let pixels = target.take_snapshot().expect("the window can be drawn");
            let mut raw = Vec::with_capacity(pixels.as_bytes().len() + 8);
            raw.extend(pixels.width().to_le_bytes());
            raw.extend(pixels.height().to_le_bytes());
            raw.extend(pixels.as_bytes());
            std::fs::write(&step[1], raw).unwrap();
        }
        "hover" => main.set_hovering(true),
        "notice" => main.set_update_version(step[1].as_str().into()),
        "images" => eprintln!(
            "{} images",
            IMAGES.swap(0, std::sync::atomic::Ordering::Relaxed)
        ),
        "size" => target.set_size(slint::LogicalSize::new(number(1), number(2))),
        "quit" => {
            let _ = slint::quit_event_loop();
            return;
        }
        other => panic!("unknown order: {other}"),
    }
    Timer::single_shot(Duration::from_millis(delay), move || next(window, steps));
}
