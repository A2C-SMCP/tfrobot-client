import { Form, Segmented } from 'antd';
import formStyles from '@/components/common/GroupedForm.module.css';
import { useTranslation } from 'react-i18next';
import { useThemeStore, type ThemeMode } from '@/stores/themeStore';
import { LanguageSelect } from './LanguageControl';

export function AppearanceSettings() {
  const { t } = useTranslation();
  const { mode, setMode } = useThemeStore();
  return (
    <Form layout="vertical" className={formStyles.form}>
      <Form.Item label={t('settings.theme')}>
        <Segmented
          value={mode}
          options={[
            { label: t('settings.themeLight'), value: 'light' },
            { label: t('settings.themeDark'), value: 'dark' },
            { label: t('settings.themeSystem'), value: 'system' },
          ]}
          onChange={(value) => setMode(value as ThemeMode)}
        />
      </Form.Item>

      <Form.Item label={t('settings.language')}>
        <LanguageSelect />
      </Form.Item>
    </Form>
  );
}
