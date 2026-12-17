//! The window has no OS title bar (`no-frame`): the menu bar carries minimise, maximise and close,
//! drags the window and resizes it from its edges. This wires those callbacks to the window.

use slint::ComponentHandle;
use slint::winit_030::winit::platform::windows::WindowExtWindows;
use slint::winit_030::winit::window::ResizeDirection;
use slint::winit_030::WinitWindowAccessor;

use lab_ui::AppWindow;

pub fn connect(ui: &AppWindow) {
    // Keeps the system drop shadow and snap behaviour a frameless window would otherwise lose.
    ui.window().with_winit_window(|w| w.set_undecorated_shadow(true));
    sync(ui);
    // Windows may start the window maximised (it remembers the last state). A frameless window
    // that is created that way overhangs the screen by 8 px on every side; maximising it again
    // after the first frames snaps it to the work area.
    let w = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(400), move || {
        if let Some(ui) = w.upgrade() {
            if ui.window().is_maximized() {
                ui.window().set_maximized(false);
                ui.window().set_maximized(true);
            }
        }
    });

    let w = ui.as_weak();
    ui.on_window_minimize(move || {
        if let Some(ui) = w.upgrade() {
            ui.window().set_minimized(true);
        }
    });
    let w = ui.as_weak();
    ui.on_window_toggle_maximize(move || {
        if let Some(ui) = w.upgrade() {
            let maximized = ui.window().is_maximized();
            ui.window().set_maximized(!maximized);
            if maximized {
                // The remembered "normal" rectangle can overhang the screen (see above): restore
                // to a sensible size instead.
                ui.window().set_size(slint::LogicalSize::new(1440.0, 900.0));
                ui.window().set_position(slint::LogicalPosition::new(120.0, 60.0));
            }
            ui.set_window_maximized(!maximized);
        }
    });
    let w = ui.as_weak();
    // The same path as the OS close button: the unsaved-changes sheet still gets its say.
    ui.on_window_close(move || {
        if let Some(ui) = w.upgrade() {
            ui.window().dispatch_event(slint::platform::WindowEvent::CloseRequested);
        }
    });
    let w = ui.as_weak();
    ui.on_window_drag(move || {
        if let Some(ui) = w.upgrade() {
            ui.window().with_winit_window(|w| {
                let _ = w.drag_window();
            });
        }
    });
    let w = ui.as_weak();
    ui.on_window_resize(move |edge| {
        let Some(ui) = w.upgrade() else { return };
        // 0 W, 1 E, 2 N, 3 S, 4 NW, 5 NE, 6 SW, 7 SE
        let dir = match edge {
            0 => ResizeDirection::West,
            1 => ResizeDirection::East,
            2 => ResizeDirection::North,
            3 => ResizeDirection::South,
            4 => ResizeDirection::NorthWest,
            5 => ResizeDirection::NorthEast,
            6 => ResizeDirection::SouthWest,
            _ => ResizeDirection::SouthEast,
        };
        ui.window().with_winit_window(|w| {
            let _ = w.drag_resize_window(dir);
        });
    });
}

/// Mirrors the real maximised state into the UI (the button shows "restore" while maximised).
pub fn sync(ui: &AppWindow) {
    ui.set_window_maximized(ui.window().is_maximized());
}
