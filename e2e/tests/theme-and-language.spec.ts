import { test, expect } from '@playwright/test';
import { mockResponses, setupInvokeMock } from '../fixtures/mock-invoke';

test.describe('Theme switching', () => {
  test('applies and switches the resolved theme to the application surface', async ({ page }) => {
    await page.emulateMedia({ colorScheme: 'light' });
    await setupInvokeMock(page);
    await page.goto('/');
    const app = page.locator('.client-app');
    await expect(app).toHaveCSS('color-scheme', 'light');
    await page.getByRole('button', { name: 'Dark', exact: true }).click();
    await expect(app).toHaveCSS('color-scheme', 'dark');
    await expect(app).toHaveCSS('background-color', 'rgb(28, 28, 30)');
    await page.getByRole('button', { name: 'Light', exact: true }).click();
    await expect(app).toHaveCSS('color-scheme', 'light');
    await expect(app).toHaveCSS('background-color', 'rgb(250, 250, 250)');
  });
});

test.describe('Global Manager account entry', () => {
  test('remains keyboard accessible in the sidebar at a narrow width', async ({ page }) => {
    await page.setViewportSize({ width: 640, height: 720 });
    await page.emulateMedia({ colorScheme: 'light' });
    await setupInvokeMock(page);
    await page.goto('/');
    const account = page.locator('.ant-layout-sider button[aria-haspopup="dialog"]');
    await expect(account).toBeVisible();
    await expect(page.getByRole('button', { name: 'Dark', exact: true })).toBeVisible();
    await expect(page.locator('.ant-layout-header').getByRole('button', { name: 'Language' })).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(640);
    await account.focus();
    await account.press('Enter');
    const dialog = page.getByRole('dialog', { name: 'Manager Account' });
    await expect(dialog).toBeVisible();
    await dialog.press('Escape');
    await expect(dialog).toBeHidden();
    await expect(account).toBeFocused();
  });
});

test.describe('Language switching', () => {
  const autoSettings = { ...(mockResponses.get_settings as object), language: 'system' };

  test('starts in the first supported system language without persisting it', async ({ page }) => {
    await setupInvokeMock(page, { get_settings: autoSettings, get_system_languages: ['de-DE', 'fr-CA', 'en-US'] });
    await page.goto('/');
    await expect(page.locator('html')).toHaveAttribute('lang', 'fr');
    await expect(page.getByRole('menuitem', { name: 'Ordinateur' })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Langue' })).toBeVisible();
    await expect(page.getByText('Connectez-vous à Manager pour discuter avec un robot disponible.')).toBeVisible();
    await page.locator('.ant-layout-sider button[aria-haspopup="dialog"]').click();
    await expect(page.getByRole('dialog').getByText('Mot de passe', { exact: true })).toBeVisible();
    const calls = await page.evaluate(() => (window as unknown as {
      __TAURI_INVOKES__: { cmd: string }[];
    }).__TAURI_INVOKES__);
    expect(calls.some(({ cmd }) => cmd === 'set_language_preference')).toBe(false);
    await page.keyboard.press('Escape');
    await page.getByRole('menuitem', { name: /Ordinateur/ }).click();
    await page.getByRole('button', { name: 'Computer A', exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Exécution MCP' })).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(page.viewportSize()!.width);
  });

  test('shares the preference across both controls and restores it after reload', async ({ page }) => {
    await setupInvokeMock(page, { get_settings: autoSettings, get_system_languages: ['de-DE'] });
    await page.goto('/');
    await expect(page.locator('html')).toHaveAttribute('lang', 'en');
    await page.getByRole('button', { name: 'Language' }).click();
    await page.getByRole('menuitem', { name: 'Français' }).click();
    await expect(page.locator('html')).toHaveAttribute('lang', 'fr');
    await page.reload();
    await expect(page.locator('html')).toHaveAttribute('lang', 'fr');
    await page.getByRole('menuitem', { name: /Paramètres/ }).click();
    await page.getByRole('tab', { name: 'Apparence' }).click();
    const select = page.getByRole('combobox', { name: 'Langue' });
    await expect(page.getByText('Français', { exact: true })).toBeVisible();
    await select.press('ArrowDown');
    await page.getByRole('option', { name: 'Suivre le système' }).click();
    await expect(page.locator('html')).toHaveAttribute('lang', 'en');
    await page.reload();
    await expect(page.locator('html')).toHaveAttribute('lang', 'en');
  });

  test('retains the old language and reports a failed save', async ({ page }) => {
    await setupInvokeMock(page, { rejectLanguageSave: true });
    await page.goto('/');
    await page.getByRole('button', { name: 'Language' }).click();
    await page.getByRole('menuitem', { name: 'Français' }).click();
    await expect(page.getByText('Could not save the language preference. Please try again.')).toBeVisible();
    await expect(page.locator('html')).toHaveAttribute('lang', 'en');
  });
});
