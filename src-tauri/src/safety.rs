use crate::input::InputAction;
use crate::vision::UiElement;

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
    ) -> SafetyDecision {
        match action {
            InputAction::TypeText { .. } if focused_is_password => {
                SafetyDecision::BlockPasswordField
            }
            InputAction::ClickElement { element_id, .. } => {
                if let Some(el) = elements.iter().find(|e| e.id == *element_id) {
                    if let Some(verb) = find_risky_verb(&el.name) {
                        return SafetyDecision::RequireConfirmation {
                            matched_verb: verb.to_string(),
                            element_label: el.name.clone(),
                        };
                    }
                }
                SafetyDecision::Allow
            }
            _ => SafetyDecision::Allow,
        }
    }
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
        let action = InputAction::TypeText {
            text: "secret123".to_string(),
            press_enter: false,
        };
        assert_eq!(
            SafetyGuard::evaluate(&action, &[], true),
            SafetyDecision::BlockPasswordField
        );
        assert_eq!(
            SafetyGuard::evaluate(&action, &[], false),
            SafetyDecision::Allow
        );
    }

    #[test]
    fn intercepts_risky_spanish_and_english_button_labels() {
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
                SafetyGuard::evaluate(&action, &elements, false),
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
                SafetyGuard::evaluate(&action, &elements, false),
                SafetyDecision::Allow,
                "expected Allow for label '{label}'"
            );
        }
    }

    #[test]
    fn folds_accents_and_handles_punctuation_boundaries() {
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
                SafetyGuard::evaluate(&action, &elements, false),
                SafetyDecision::RequireConfirmation {
                    matched_verb: (*expected_verb).to_string(),
                    element_label: (*label).to_string(),
                },
                "expected RequireConfirmation for label '{label}'"
            );
        }
    }

    #[test]
    fn allows_non_typing_actions_and_missing_elements() {
        let click_missing = InputAction::ClickElement {
            element_id: 99,
            button: MouseButton::Left,
            double: false,
        };
        assert_eq!(
            SafetyGuard::evaluate(&click_missing, &[], true),
            SafetyDecision::Allow
        );

        let click_point = InputAction::ClickPoint {
            x_norm: 0.5,
            y_norm: 0.5,
            button: MouseButton::Left,
            double: false,
        };
        assert_eq!(
            SafetyGuard::evaluate(&click_point, &[], true),
            SafetyDecision::Allow
        );

        let scroll = InputAction::Scroll {
            direction: ScrollDir::Down,
            amount: 3,
            x_norm: None,
            y_norm: None,
        };
        assert_eq!(SafetyGuard::evaluate(&scroll, &[], true), SafetyDecision::Allow);
    }
}
