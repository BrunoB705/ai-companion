import type { Language } from "../lib/tauri";
import { en } from "./en";
import { es, type TranslationDict } from "./es";

const dictionaries: Record<Language, TranslationDict> = {
  es,
  en,
};

export type { TranslationDict };

export function t(lang: Language): TranslationDict {
  return dictionaries[lang] ?? es;
}

const TECHNICAL_PATTERN =
  /(\bHTTP\b|\bstatus\s*\d{3}\b|\b(401|403|404|429|500|502|503)\b|\berrno\b|\bos error\b|\bstack\b|\btrace\b|\bexception\b|invalid_api_key|unauthorized|forbidden)/i;

/**
 * Ensures error messages shown to non-technical users never leak raw HTTP codes
 * or low-level system jargon. Already-friendly backend messages pass through.
 */
export function toFriendlyError(err: unknown, lang: Language): string {
  const dict = t(lang);
  const raw =
    typeof err === "string"
      ? err
      : err instanceof Error
        ? err.message
        : "";
  const trimmed = raw.trim();

  if (!trimmed) {
    return dict.errors.generic;
  }

  if (/\b401\b|unauthorized|invalid_api_key/i.test(trimmed)) {
    return dict.errors.invalidKey;
  }
  if (/\b429\b|rate.?limit/i.test(trimmed)) {
    return dict.errors.rateLimited;
  }
  if (/econnrefused|network error|failed to fetch|dns error|timed out/i.test(trimmed)) {
    return dict.errors.connection;
  }
  if (TECHNICAL_PATTERN.test(trimmed)) {
    return dict.errors.generic;
  }

  return trimmed;
}
