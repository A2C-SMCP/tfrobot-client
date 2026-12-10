import { createElement } from 'react';
import {
  ChatTimelineItem,
  ChatUiCopyProvider,
  defaultChatRendererRegistry,
} from '@turingfocus/chat-ui-antd';
import { render, screen } from '../helpers/render';
import { describe, expect, it, vi } from 'vitest';
import i18n, { resolveLanguage } from '@/i18n';
import en from '@/locales/en/translation.json';
import fr from '@/locales/fr/translation.json';
import { chatUiLabels } from '@/components/Chat/chatBridge';

interface Catalog {
  [key: string]: string | Catalog;
}

function entries(catalog: Catalog, prefix = ''): [string, string][] {
  return Object.entries(catalog).flatMap(([name, value]): [string, string][] => {
    const key = prefix ? `${prefix}.${name}` : name;
    return typeof value === 'string' ? [[key, value]] : entries(value, key);
  });
}

describe('interface languages', () => {
  it('resolves valid manual choices first, then the first supported system locale, then the package default and English', () => {
    expect(resolveLanguage('en', ['fr-CA'], 'zh')).toBe('en');
    expect(resolveLanguage('zh_CN', ['fr-CA'])).toBe('zh');
    expect(resolveLanguage('system', ['de-DE', 'fr-CA', 'en-US'], 'en')).toBe('fr');
    expect(resolveLanguage('fr-!', ['es-MX', 'zh-Hant-TW'])).toBe('zh');
    expect(resolveLanguage(null, ['ja-JP'], 'fr-FR')).toBe('fr');
    expect(resolveLanguage(null, ['ja-JP'], 'invalid!')).toBe('en');
    expect(resolveLanguage(null, ['ja-JP'], '')).toBe('en');
  });

  it('matches supported language tags on WebViews without Intl.Locale', () => {
    vi.stubGlobal('Intl', Object.create(Intl, { Locale: { value: undefined } }));
    try {
      expect(resolveLanguage('fr', ['en-US'])).toBe('fr');
      expect(resolveLanguage(undefined, ['de-DE', 'fr-CA'])).toBe('fr');
      expect(resolveLanguage('zh-Hant-TW', ['en-US'])).toBe('zh');
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('ships English and French strings for the same keys and preserves their placeholders', () => {
    const english = new Map(entries(en));
    const french = new Map(entries(fr));
    expect([...french.keys()].sort()).toEqual([...english.keys()].sort());
    const placeholders = (value: string) => value.match(/{{[^{}]+}}|<\/?\d+\s*\/?>/g)?.sort() ?? [];
    for (const [key, source] of english) {
      const translation = french.get(key) ?? '';
      expect(translation.trim(), key).not.toBe('');
      expect(placeholders(translation), key).toEqual(placeholders(source));
    }
  });

  it('localizes built-in Chat Kit controls without changing message content', () => {
    const t = i18n.getFixedT('fr');
    render(createElement(ChatUiCopyProvider, {
      value: (key, fallback, values) => t(`chat.embeddedControls.${key}`, { ...values, defaultValue: fallback }),
    }, createElement(ChatTimelineItem, {
      registry: defaultChatRendererRegistry,
      item: {
        kind: 'message',
        id: 'contact-message',
        conversationId: 'conversation-42',
        role: 'tool',
        createdAt: 0,
        content: { kind: 'contact', displayName: '客户联系人', summary: 'External contact' },
      },
    })));
    expect(screen.getByRole('group', { name: 'Outil' })).toBeVisible();
    expect(screen.getByLabelText('Fiche de contact')).toHaveTextContent('客户联系人');
  });

  it('localizes a tool event while preserving its name and service output', () => {
    const t = i18n.getFixedT('fr');
    render(createElement(ChatUiCopyProvider, {
      value: (key, fallback, values) => t(`chat.embeddedControls.${key}`, { ...values, defaultValue: fallback }),
    }, createElement(ChatTimelineItem, {
      registry: defaultChatRendererRegistry,
      item: {
        kind: 'agent-event',
        eventCategory: 'tool',
        eventType: 'tool',
        id: 'tool-event',
        conversationId: 'conversation-42',
        createdAt: 0,
        status: 'failed',
        transitions: [
          { id: 'start', status: 'running', occurredAt: 0 },
          {
            id: 'end',
            status: 'failed',
            occurredAt: 1,
            toolCall: { name: 'external_tool' },
            toolReturn: { success: false, done: true, result: '原始工具输出' },
          },
        ],
      },
    })));
    expect(screen.getByRole('tab', { name: /En cours/ })).toBeVisible();
    expect(screen.getByText(/Résultat : Échec/)).toHaveTextContent('Terminé : Oui');
    expect(screen.getAllByText('external_tool').length).toBeGreaterThan(0);
    expect(screen.getByText('原始工具输出')).toBeVisible();
  });

  it('distinguishes French authorization actions from their resulting state', () => {
    const t = i18n.getFixedT('fr');
    expect(t('mcp.authorization.authorize')).toBe('Autoriser');
    expect(t('mcp.authorization.authorized')).toBe('Autorisé');
    expect(t('mcp.authorization.clear')).toBe('Effacer l’autorisation');
    expect(t('computer.configSave.retry')).toBe('Réessayer l’enregistrement');
  });

  it('provides French chat labels and retains existing conversation titles', () => {
    const t = i18n.getFixedT('fr');
    const labels = chatUiLabels((key, options) => t(key, options), 'fr');
    expect(labels.composerPlaceholder).toBe('Écrire un message');
    expect(labels.send).toBe('Envoyer');
    expect(labels.formatInteractionConversationTitle?.('42', undefined)).toBe('Conversation 42');
    expect(labels.formatInteractionConversationTitle?.('42', '客户会话')).toBe('客户会话');
  });
});
