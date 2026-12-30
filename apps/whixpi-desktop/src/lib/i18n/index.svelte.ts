import { tr, type Translations } from './tr';
import { en } from './en';
import type { UiLanguage } from '../types';

const dictionaries: Record<UiLanguage, Translations> = { tr, en };

class I18nStore {
  lang = $state<UiLanguage>('tr');

  get t(): Translations {
    return dictionaries[this.lang];
  }

  setLanguage(next: UiLanguage) {
    this.lang = next;
    if (typeof document !== 'undefined') {
      document.documentElement.lang = next;
    }
  }
}

export const i18n = new I18nStore();
