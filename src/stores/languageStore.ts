import { invoke } from '@tauri-apps/api/core';
import { create } from 'zustand';
import i18n, { resolveLanguage, supportedLanguage, type UiLanguage } from '@/i18n';

export type LanguagePreference = UiLanguage | 'system';

export const languageChoices = [
  { value: 'zh', label: '中文' },
  { value: 'en', label: 'English' },
  { value: 'fr', label: 'Français' },
] as const;

async function readSystemLanguages(): Promise<readonly string[]> {
  try {
    const languages = await invoke<string[]>('get_system_languages');
    if (languages?.length) return languages;
  } catch (error) {
    console.error('Failed to read system languages', error);
  }
  return navigator.languages;
}

async function applyPreference(preference: LanguagePreference) {
  const languages = preference === 'system' ? await readSystemLanguages() : [];
  // A slower system refresh must not overwrite a newer manual preference.
  if (useLanguageStore.getState().preference === preference) {
    await i18n.changeLanguage(resolveLanguage(preference, languages));
  }
}

interface LanguageState {
  preference: LanguagePreference;
  saving: boolean;
  setPreference: (preference: LanguagePreference) => Promise<void>;
}

export const useLanguageStore = create<LanguageState>((set, get) => ({
  preference: 'system',
  saving: false,
  setPreference: async (preference) => {
    const current = get();
    if (current.saving || current.preference === preference) return;

    set({ saving: true });
    try {
      await invoke('set_language_preference', { language: preference });
      set({ preference });
      await applyPreference(preference);
    } finally {
      set({ saving: false });
    }
  },
}));

export async function initializeLanguage() {
  let stored: string | undefined;
  try {
    stored = await invoke<string>('get_language_preference');
  } catch (error) {
    console.error('Failed to read language preference', error);
  }
  const preference = supportedLanguage(stored) ?? 'system';
  useLanguageStore.setState({ preference });
  await applyPreference(preference);

  window.addEventListener('languagechange', () => {
    if (useLanguageStore.getState().preference === 'system') {
      void applyPreference('system');
    }
  });
}
