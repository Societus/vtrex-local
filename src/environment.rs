//! Environment detection — card C2 step 7.
//!
//! `$WAYLAND_DISPLAY` (Wayland) / `$DISPLAY` (X11) / neither (headless)
//! → a recommended `management` config value. The config value itself
//! stays user-authoritative (spec §7b: management surface); detection only
//! informs the recommendation. Headless is the first-class v1 mode
//! (constraint 8): no display server → TUI, display server → GUI is viable.

use crate::config::Management;

/// What the detection found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Environment {
    pub wayland: bool,
    pub x11: bool,
}

impl Environment {
    /// True when no display server is present.
    pub fn headless(&self) -> bool {
        !self.wayland && !self.x11
    }

    /// Recommended `management` value: a GUI needs a display server;
    /// headless environments get the TUI.
    pub fn recommended_management(&self) -> Management {
        if self.headless() {
            Management::Tui
        } else {
            Management::Gui
        }
    }
}

/// Detect from the process environment.
pub fn detect() -> Environment {
    detect_from(
        std::env::var_os("WAYLAND_DISPLAY").is_some(),
        std::env::var_os("DISPLAY").is_some(),
    )
}

/// Pure detection core — unit fixtures cover all three cases without
/// touching the process environment.
pub fn detect_from(wayland: bool, x11: bool) -> Environment {
    Environment { wayland, x11 }
}

/// Information-light JSON view for `GET /api/status`.
pub fn describe() -> serde_json::Value {
    let environment = detect();
    let recommended = match environment.recommended_management() {
        Management::Tui => "tui",
        Management::Gui => "gui",
    };
    serde_json::json!({
        "wayland": environment.wayland,
        "x11": environment.x11,
        "headless": environment.headless(),
        "recommended_management": recommended,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wayland_case_recommends_gui() {
        let environment = detect_from(true, false);
        assert!(!environment.headless());
        assert_eq!(environment.recommended_management(), Management::Gui);
    }

    #[test]
    fn x11_case_recommends_gui() {
        let environment = detect_from(false, true);
        assert!(!environment.headless());
        assert_eq!(environment.recommended_management(), Management::Gui);
    }

    #[test]
    fn headless_case_recommends_tui() {
        let environment = detect_from(false, false);
        assert!(environment.headless());
        assert_eq!(environment.recommended_management(), Management::Tui);
    }

    #[test]
    fn describe_shape_is_stable() {
        let value = describe();
        assert!(value["wayland"].is_boolean());
        assert!(value["x11"].is_boolean());
        assert!(value["headless"].is_boolean());
        assert!(matches!(
            value["recommended_management"].as_str(),
            Some("tui") | Some("gui")
        ));
    }
}
