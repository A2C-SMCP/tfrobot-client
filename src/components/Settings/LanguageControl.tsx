import { GlobalOutlined } from '@ant-design/icons';
import { App, Button, Dropdown, Select } from 'antd';
import { useTranslation } from 'react-i18next';
import { languageChoices, useLanguageStore, type LanguagePreference } from '@/stores/languageStore';

function useLanguageControl() {
  const { t } = useTranslation();
  const { message } = App.useApp();
  const { preference, saving, setPreference } = useLanguageStore();
  const options = [
    { value: 'system' as const, label: t('settings.languageSystem') },
    ...languageChoices,
  ];

  const select = async (value: LanguagePreference) => {
    try {
      await setPreference(value);
    } catch {
      void message.error(t('settings.languageSaveFailed'));
    }
  };

  return { label: t('settings.language'), options, preference, saving, select };
}

export function LanguageSelect() {
  const { label, options, preference, saving, select } = useLanguageControl();
  return (
    <Select
      aria-label={label}
      disabled={saving}
      virtual={false}
      value={preference}
      onChange={select}
      style={{ width: 220, maxWidth: '100%' }}
      options={options}
    />
  );
}

export function LanguageMenu({ className }: { className: string }) {
  const { label, options, preference, saving, select } = useLanguageControl();
  return (
    <Dropdown
      disabled={saving}
      trigger={['click']}
      menu={{
        selectable: true,
        selectedKeys: [preference],
        items: options.map(({ value, label }) => ({
          key: value,
          label,
          onClick: () => { void select(value); },
        })),
      }}
    >
      <Button
        type="text"
        className={className}
        aria-label={label}
        aria-haspopup="menu"
        icon={<GlobalOutlined />}
      />
    </Dropdown>
  );
}
