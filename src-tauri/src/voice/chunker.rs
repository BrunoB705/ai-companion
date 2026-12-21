const FIRST_CLAUSE_BUFFER_MIN_CHARS: usize = 45;
const FIRST_CLAUSE_LEFT_MIN_CHARS: usize = 20;

const ABBREVIATIONS: &[&str] = &[
    "sr.", "sra.", "srta.", "dr.", "dra.", "ing.", "lic.", "etc.", "ej.", "p.ej.", "vs.", "mr.",
    "mrs.", "ms.", "st.", "no.", "núm.", "num.",
];

#[derive(Debug, Default)]
pub struct SentenceChunker {
    buffer: String,
    emitted_first: bool,
}

impl SentenceChunker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, delta: &str) -> Vec<String> {
        self.buffer.push_str(delta);
        let mut out = Vec::new();

        while let Some(split_byte_idx) = self.find_split_index() {
            let chunk_raw = self.buffer[..split_byte_idx].to_string();
            let remainder = self.buffer[split_byte_idx..].trim_start().to_string();
            self.buffer = remainder;

            let cleaned = clean_for_speech(&chunk_raw);
            if !cleaned.is_empty() {
                self.emitted_first = true;
                out.push(cleaned);
            }
        }

        out
    }

    pub fn finish(&mut self) -> Option<String> {
        let raw = std::mem::take(&mut self.buffer);
        let cleaned = clean_for_speech(&raw);
        if cleaned.is_empty() {
            None
        } else {
            self.emitted_first = true;
            Some(cleaned)
        }
    }

    fn find_split_index(&self) -> Option<usize> {
        let chars: Vec<(usize, char)> = self.buffer.char_indices().collect();
        let allow_clause = !self.emitted_first && chars.len() >= FIRST_CLAUSE_BUFFER_MIN_CHARS;

        for i in 0..chars.len() {
            let (byte_idx, ch) = chars[i];
            let next_char = chars.get(i + 1).map(|&(_, c)| c);

            if ch == '\n' {
                let end_idx = byte_idx + ch.len_utf8();
                let left = self.buffer[..end_idx].trim();
                if !left.is_empty() {
                    return Some(end_idx);
                }
                continue;
            }

            if matches!(ch, '!' | '?') {
                if let Some(next) = next_char {
                    if next.is_whitespace() {
                        return Some(byte_idx + ch.len_utf8());
                    }
                }
                continue;
            }

            if ch == '.' {
                let Some(next) = next_char else {
                    continue;
                };
                if !next.is_whitespace() {
                    continue;
                }
                let prev = if i > 0 { Some(chars[i - 1].1) } else { None };
                let end_idx = byte_idx + ch.len_utf8();
                if is_decimal_or_list_dot(&self.buffer[..end_idx], prev, next) {
                    continue;
                }
                if is_abbreviation(&self.buffer[..end_idx]) {
                    continue;
                }
                return Some(end_idx);
            }

            if allow_clause && matches!(ch, ',' | ';' | ':') {
                if let Some(next) = next_char {
                    if next.is_whitespace() && i + 1 >= FIRST_CLAUSE_LEFT_MIN_CHARS {
                        return Some(byte_idx + ch.len_utf8());
                    }
                }
            }
        }

        None
    }
}

fn is_decimal_or_list_dot(prefix_with_dot: &str, prev: Option<char>, next: char) -> bool {
    if prev.is_some_and(|c| c.is_ascii_digit()) && next.is_ascii_digit() {
        return true;
    }
    let trimmed = prefix_with_dot.trim_start();
    if let Some(without_dot) = trimmed.strip_suffix('.') {
        if !without_dot.is_empty() && without_dot.chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    false
}

fn is_abbreviation(prefix_with_dot: &str) -> bool {
    let last_word = prefix_with_dot
        .split_whitespace()
        .last()
        .unwrap_or("")
        .trim_start_matches(|c: char| matches!(c, '(' | '[' | '"' | '«' | '¿' | '¡'))
        .to_lowercase();

    ABBREVIATIONS.iter().any(|&abbr| last_word == abbr)
}

pub fn clean_for_speech(raw: &str) -> String {
    let mut lines = Vec::new();
    for line in raw.lines() {
        let mut s = line.trim();
        if s.is_empty() {
            continue;
        }
        // Strip markdown heading prefixes (#, ##, ###).
        let stripped_hashes = s.trim_start_matches('#');
        if stripped_hashes.len() < s.len() && stripped_hashes.starts_with(' ') {
            s = stripped_hashes.trim_start();
        }
        // Strip bullet prefixes (- , * , + ).
        for bullet in ["- ", "* ", "+ "] {
            if let Some(rest) = s.strip_prefix(bullet) {
                s = rest.trim_start();
                break;
            }
        }
        lines.push(strip_inline_markdown(s));
    }

    let joined = lines.join(" ");
    let collapsed = joined.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().any(|c| c.is_alphanumeric()) {
        collapsed
    } else {
        String::new()
    }
}

fn strip_inline_markdown(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        // Convert markdown links [text](url) -> text.
        if chars[i] == '[' {
            if let Some(close_bracket) = chars[i + 1..].iter().position(|&c| c == ']') {
                let bracket_end = i + 1 + close_bracket;
                if chars.get(bracket_end + 1) == Some(&'(') {
                    if let Some(close_paren) =
                        chars[bracket_end + 2..].iter().position(|&c| c == ')')
                    {
                        let link_text: String = chars[i + 1..bracket_end].iter().collect();
                        result.push_str(&link_text);
                        i = bracket_end + 2 + close_paren + 1;
                        continue;
                    }
                }
            }
        }

        // Remove common inline formatting markers.
        if chars[i] == '`' {
            i += 1;
            continue;
        }
        if chars[i] == '*' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            continue;
        }
        if chars[i] == '_' && chars.get(i + 1) == Some(&'_') {
            i += 2;
            continue;
        }
        result.push(chars[i]);
        i += 1;
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_spanish_and_english_sentences_with_utf8() {
        let mut chunker = SentenceChunker::new();
        assert!(chunker.push("¡Hola!").is_empty());
        let first = chunker.push(" ¿Cómo estás? ");
        assert_eq!(first, vec!["¡Hola!", "¿Cómo estás?"]);
        assert!(chunker.push("Everything works nicely.").is_empty());
        assert_eq!(chunker.finish(), Some("Everything works nicely.".into()));
    }

    #[test]
    fn does_not_split_abbreviations_decimals_or_list_numbers() {
        let mut chunker = SentenceChunker::new();
        let emitted = chunker.push("1. El Dr. García pidió p.ej. 3.14 litros. Gracias.");
        assert_eq!(emitted, vec!["1. El Dr. García pidió p.ej. 3.14 litros."]);
        assert_eq!(chunker.finish(), Some("Gracias.".into()));

        let mut c2 = SentenceChunker::new();
        let emitted2 = c2.push("Mr. Smith lives on Main St. right now. Ok ");
        assert_eq!(emitted2, vec!["Mr. Smith lives on Main St. right now."]);
        assert_eq!(c2.finish(), Some("Ok".into()));
    }

    #[test]
    fn early_clause_cut_applies_only_before_first_emitted_chunk() {
        let mut chunker = SentenceChunker::new();
        let out = chunker.push(
            "Primero voy a revisar la pantalla activa, y después te indico el botón exacto para continuar.",
        );
        assert_eq!(out[0], "Primero voy a revisar la pantalla activa,");
        assert!(chunker.finish().is_some());

        // After first chunk, commas should NOT trigger an early clause split.
        let mut chunker2 = SentenceChunker::new();
        assert_eq!(chunker2.push("Listo. "), vec!["Listo."]);
        let long_with_comma =
            "Ahora estoy mirando tu navegador abierto, y todavía sigo leyendo los elementos";
        assert!(chunker2.push(long_with_comma).is_empty());
        assert_eq!(chunker2.finish(), Some(long_with_comma.into()));
    }

    #[test]
    fn strips_markdown_and_skips_symbol_only_fragments() {
        assert_eq!(
            clean_for_speech("## Paso **clave**: pulsa `[Guardar](https://example.com)`."),
            "Paso clave: pulsa Guardar."
        );
        assert_eq!(clean_for_speech("- **Abrir** __Chrome__"), "Abrir Chrome");
        assert_eq!(clean_for_speech("... *** ---"), "");

        let mut chunker = SentenceChunker::new();
        assert_eq!(chunker.push("Primera línea\nSegunda línea"), vec!["Primera línea"]);
        assert_eq!(chunker.finish(), Some("Segunda línea".into()));
    }
}
