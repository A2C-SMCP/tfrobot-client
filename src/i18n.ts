import i18n from 'i18next';
import { initReactI18next } from 'react-i18next';
import en from './locales/en/translation.json';
import fr from './locales/fr/translation.json';
import zh from './locales/zh/translation.json';

export type UiLanguage = 'en' | 'fr' | 'zh';

export function supportedLanguage(tag: unknown): UiLanguage | undefined {
  if (typeof tag !== 'string') return undefined;
  try {
    const [locale] = Intl.getCanonicalLocales(tag.trim().replace(/_/g, '-'));
    const language = locale.split('-')[0];
    if (language === 'en' || language === 'fr' || language === 'zh') return language;
  } catch {
    // Old or corrupt settings can contain invalid tags.
  }
  return undefined;
}

export function resolveLanguage(
  preference: unknown,
  systemLanguages: readonly string[],
  packageLanguage: unknown = import.meta.env.VITE_TFROBOT_DEFAULT_LANGUAGE,
): UiLanguage {
  return supportedLanguage(preference)
    ?? systemLanguages.map(supportedLanguage).find((language) => language !== undefined)
    ?? supportedLanguage(packageLanguage)
    ?? 'en';
}

void i18n.use(initReactI18next).init({
  resources: {
    en: { translation: en },
    fr: { translation: fr },
    zh: { translation: zh },
  },
  lng: resolveLanguage(undefined, navigator.languages),
  fallbackLng: 'en',
  interpolation: {
    escapeValue: false,
  },
});

export default i18n;
