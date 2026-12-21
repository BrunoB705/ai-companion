pub mod abort;
pub mod win32_input;

pub use abort::AbortMonitor;
pub use win32_input::Win32InputController;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::storage::MouseSpeed;
use crate::vision::{MonitorGeometry, UiElement};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScrollDir {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum InputAction {
    ClickElement {
        element_id: usize,
        button: MouseButton,
        double: bool,
    },
    ClickPoint {
        x_norm: f32,
        y_norm: f32,
        button: MouseButton,
        double: bool,
    },
    TypeText {
        text: String,
        press_enter: bool,
    },
    PressKeys {
        keys: Vec<String>,
    },
    Scroll {
        direction: ScrollDir,
        amount: i32,
        x_norm: Option<f32>,
        y_norm: Option<f32>,
    },
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum InputError {
    #[error("action aborted")]
    Aborted,
    #[error("element {0} not found")]
    ElementNotFound(usize),
    #[error("win32 input error: {0}")]
    Win32(String),
    #[error("invalid key: {0}")]
    InvalidKey(String),
}

pub trait InputController: Send + Sync {
    fn execute(
        &self,
        action: &InputAction,
        elements: &[UiElement],
        monitor: &MonitorGeometry,
        speed: MouseSpeed,
        abort: &AbortMonitor,
    ) -> Result<(), InputError>;
}
