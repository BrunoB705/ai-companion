use crate::input::InputAction;
use crate::vision::{image_coords_to_screen, MonitorGeometry, UiElement};

const RISKY_VERBS: &[&str] = &[
    "enviar",
    "send",
    "eliminar",
    "borrar",
    "delete",
    "remove",
    "pagar",
    "comprar",
    "pay",
    "buy",
    "checkout",
    "instalar",
    "install",
    "desinstalar",
    "uninstall",
    "publicar",
    "publish",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyDecision {
    Allow,
    BlockPasswordField,
    RequireConfirmation {
        matched_verb: String,
        element_label: String,
    },
}

pub struct SafetyGuard;

impl SafetyGuard {
    pub fn evaluate(
        action: &InputAction,
        elements: &[UiElement],
        focused_is_password: bool,
        monitor: &MonitorGeometry,
    ) -> SafetyDecision {
        match action {
            InputAction::TypeText { .. } if focused_is_password => {
                SafetyDecision::BlockPasswordField
            }
            InputAction::ClickElement { element_id, .. } => {
                if let Some(el) = elements.iter().find(|e| e.id == *element_id) {
                    return check_element_risk(el);
                }
                SafetyDecision::Allow
            }
            InputAction::ClickPoint { x_norm, y_norm, .. } => {
                if monitor.physical_width == 0 || monitor.physical_height == 0 {
                    return SafetyDecision::Allow;
                }
                let (sx, sy) = image_coords_to_screen(*x_norm, *y_norm, monitor);
                let min_x = i64::from(monitor.origin_x);
                let min_y = i64::from(monitor.origin_y);
                let max_x = min_x + i64::from(monitor.physical_width) - 1;
                let max_y = min_y + i64::from(monitor.physical_height) - 1;
                let px = i64::from(sx).clamp(min_x, max_x);
                let py = i64::from(sy).clamp(min_y, max_y);

                if let Some(el) = hit_test_smallest_element(elements, px, py) {
                    return check_element_risk(el);
                }
                SafetyDecision::Allow
            }
            _ => SafetyDecision::Allow,
        }
    }
}

fn check_element_risk(el: &UiElement) -> SafetyDecision {
    if let Some(verb) = find_risky_verb(&el.name) {
        SafetyDecision::RequireConfirmation {
            matched_verb: verb.to_string(),
            element_label: el.name.clone(),
        }
    } else {
        SafetyDecision::Allow
    }
}

fn hit_test_smallest_element(elements: &[UiElement], px: i64, py: i64) -> Option<&UiElement> {
    let mut best: Option<(&UiElement, i64)> = None;
    for el in elements {
        if el.bbox.width <= 0 || el.bbox.height <= 0 {
            continue;
        }
        let x0 = i64::from(el.bbox.x);
        let y0 = i64::from(el.bbox.y);
        let w = i64::from(el.bbox.width);
        let h = i64::from(el.bbox.height);
        let x1 = x0 + w;
        let y1 = y0 + h;
        if px >= x0 && px < x1 && py >= y0 && py < y1 {
            let area = w * h;
            if best.is_none_or(|(_, best_area)| area < best_area) {
                best = Some((el, area));
            }
        }
    }
    best.map(|(el, _)| el)
}

fn fold_to_ascii_lower(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars().flat_map(|c| c.to_lowercase()) {
        // Skip combining diacritical marks so NFD strings fold the same as NFC.
        if ('\u{0300}'..='\u{036F}').contains(&ch) {
            continue;
        }
        let folded = match ch {
            'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            other => other,
        };
        out.push(folded);
    }
    out
}

fn find_risky_verb(label: &str) -> Option<&'static str> {
    let folded = fold_to_ascii_lower(label);
    for token in folded.split(|c: char| !c.is_alphanumeric()) {
        if token.is_empty() {
            continue;
        }
        if let Some(&verb) = RISKY_VERBS.iter().find(|&&v| v == token) {
            return Some(verb);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{MouseButton, ScrollDir};
    use crate::vision::Rect;

    fn test_monitor() -> MonitorGeometry {
        MonitorGeometry {
            origin_x: 0,
            origin_y: 0,
            physical_width: 1000,
            physical_height: 1000,
            dpi_scale: 1.0,
        }
    }

    fn element(id: usize, name: &str) -> UiElement {
        UiElement {
            id,
            name: name.to_string(),
            control_type: "Button".to_string(),
            bbox: Rect {
                x: 100,
                y: 100,
                width: 120,
                height: 40,
            },
            is_password: false,
            is_enabled: true,
        }
    }

    #[test]
    fn blocks_type_text_when_focused_is_password() {
        let monitor = test_monitor();
        let action = InputAction::TypeText {
            text: "secret123".to_string(),
            press_enter: false,
        };
        assert_eq!(
            SafetyGuard::evaluate(&action, &[], true, &monitor),
            SafetyDecision::BlockPasswordField
        );
        assert_eq!(
            SafetyGuard::evaluate(&action, &[], false, &monitor),
            SafetyDecision::Allow
        );
    }

    #[test]
    fn intercepts_risky_spanish_and_english_button_labels() {
        let monitor = test_monitor();
        let risky = [
            ("Enviar mensaje", "enviar"),
            ("Eliminar archivo", "eliminar"),
            ("Borrar historial", "borrar"),
            ("Pagar ahora", "pagar"),
            ("Comprar licencia", "comprar"),
            ("Send", "send"),
            ("Delete", "delete"),
            ("Remove item", "remove"),
            ("Pay now", "pay"),
            ("Buy", "buy"),
            ("Checkout", "checkout"),
            ("Instalar actualización", "instalar"),
            ("Install", "install"),
            ("Desinstalar app", "desinstalar"),
            ("Uninstall", "uninstall"),
            ("Publicar cambio", "publicar"),
            ("Publish", "publish"),
        ];

        for (idx, (label, expected_verb)) in risky.iter().enumerate() {
            let elements = vec![element(idx, label)];
            let action = InputAction::ClickElement {
                element_id: idx,
                button: MouseButton::Left,
                double: false,
            };
            assert_eq!(
                SafetyGuard::evaluate(&action, &elements, false, &monitor),
                SafetyDecision::RequireConfirmation {
                    matched_verb: (*expected_verb).to_string(),
                    element_label: (*label).to_string(),
                },
                "expected RequireConfirmation for label '{label}'"
            );
        }

        let safe = ["Abrir carpeta", "Siguiente", "Buyer guide", "Opened", "Removed"];
        for (idx, label) in safe.iter().enumerate() {
            let elements = vec![element(idx, label)];
            let action = InputAction::ClickElement {
                element_id: idx,
                button: MouseButton::Left,
                double: false,
            };
            assert_eq!(
                SafetyGuard::evaluate(&action, &elements, false, &monitor),
                SafetyDecision::Allow,
                "expected Allow for label '{label}'"
            );
        }
    }

    #[test]
    fn folds_accents_and_handles_punctuation_boundaries() {
        let monitor = test_monitor();
        let cases = [
            ("ENVÍAR!", "enviar"),
            ("e\u{0301}liminar".trim(), "eliminar"),
            ("auto-delete", "delete"),
            ("Pagar/Confirmar", "pagar"),
            ("Publícár", "publicar"),
        ];

        for (idx, (label, expected_verb)) in cases.iter().enumerate() {
            let elements = vec![element(idx, label)];
            let action = InputAction::ClickElement {
                element_id: idx,
                button: MouseButton::Left,
                double: false,
            };
            assert_eq!(
                SafetyGuard::evaluate(&action, &elements, false, &monitor),
                SafetyDecision::RequireConfirmation {
                    matched_verb: (*expected_verb).to_string(),
                    element_label: (*label).to_string(),
                },
                "expected RequireConfirmation for label '{label}'"
            );
        }
    }

    #[test]
    fn click_point_inside_risky_button_requires_confirmation() {
        let monitor = test_monitor();
        let outer_container = UiElement {
            id: 1,
            name: "Panel de correo".to_string(),
            control_type: "Pane".to_string(),
            bbox: Rect {
                x: 100,
                y: 100,
                width: 600,
                height: 400,
            },
            is_password: false,
            is_enabled: true,
        };
        let inner_risky = UiElement {
            id: 2,
            name: "Enviar correo".to_string(),
            control_type: "Button".to_string(),
            bbox: Rect {
                x: 300,
                y: 250,
                width: 120,
                height: 50,
            },
            is_password: false,
            is_enabled: true,
        };
        let elements = vec![outer_container, inner_risky];

        // Point inside both outer safe container and inner risky button picks smallest-area inner button.
        let click_inner = InputAction::ClickPoint {
            x_norm: 0.35,
            y_norm: 0.27,
            button: MouseButton::Left,
            double: false,
        };
        assert_eq!(
            SafetyGuard::evaluate(&click_inner, &elements, false, &monitor),
            SafetyDecision::RequireConfirmation {
                matched_verb: "enviar".to_string(),
                element_label: "Enviar correo".to_string(),
            }
        );

        // Point inside outer safe container but outside inner risky button returns Allow.
        let click_outer = InputAction::ClickPoint {
            x_norm: 0.15,
            y_norm: 0.15,
            button: MouseButton::Left,
            double: false,
        };
        assert_eq!(
            SafetyGuard::evaluate(&click_outer, &elements, false, &monitor),
            SafetyDecision::Allow
        );

        // Point completely outside all elements returns Allow.
        let click_outside = InputAction::ClickPoint {
            x_norm: 0.95,
            y_norm: 0.95,
            button: MouseButton::Left,
            double: false,
        };
        assert_eq!(
            SafetyGuard::evaluate(&click_outside, &elements, false, &monitor),
            SafetyDecision::Allow
        );

        // Bottom-right corner clamps inside [origin, origin + size - 1] and hits edge button.
        let edge_risky = UiElement {
            id: 3,
            name: "Delete".to_string(),
            control_type: "Button".to_string(),
            bbox: Rect {
                x: 900,
                y: 900,
                width: 100,
                height: 100,
            },
            is_password: false,
            is_enabled: true,
        };
        let click_corner = InputAction::ClickPoint {
            x_norm: 1.0,
            y_norm: 1.0,
            button: MouseButton::Left,
            double: false,
        };
        assert_eq!(
            SafetyGuard::evaluate(&click_corner, &[edge_risky], false, &monitor),
            SafetyDecision::RequireConfirmation {
                matched_verb: "delete".to_string(),
                element_label: "Delete".to_string(),
            }
        );
    }

    #[test]
    fn allows_non_typing_actions_and_missing_elements() {
        let monitor = test_monitor();
        let click_missing = InputAction::ClickElement {
            element_id: 99,
            button: MouseButton::Left,
            double: false,
        };
        assert_eq!(
            SafetyGuard::evaluate(&click_missing, &[], true, &monitor),
            SafetyDecision::Allow
        );

        let click_point = InputAction::ClickPoint {
            x_norm: 0.5,
            y_norm: 0.5,
            button: MouseButton::Left,
            double: false,
        };
        assert_eq!(
            SafetyGuard::evaluate(&click_point, &[], true, &monitor),
            SafetyDecision::Allow
        );

        let scroll = InputAction::Scroll {
            direction: ScrollDir::Down,
            amount: 3,
            x_norm: None,
            y_norm: None,
        };
        assert_eq!(
            SafetyGuard::evaluate(&scroll, &[], true, &monitor),
            SafetyDecision::Allow
        );
    }
}
