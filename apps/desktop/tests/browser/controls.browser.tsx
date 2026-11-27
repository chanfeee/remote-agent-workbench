import { useState } from 'react';
import { expect, it } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { Modal } from '../../src/ui/controls';
import { SelectField } from '../../src/ui/SelectField';
import { render } from './render';

function Selection() {
  const [value, setValue] = useState('system');
  return (
    <SelectField
      label="Appearance"
      value={value}
      options={[
        { value: 'system', label: 'System' },
        { value: 'unavailable', label: 'Unavailable', disabled: true },
        { value: 'dark', label: 'Dark' },
      ]}
      onValueChange={setValue}
    />
  );
}

it('changes an appearance setting by keyboard and skips disabled options', async () => {
  render(<Selection />);
  const select = page.getByRole('combobox', { name: 'Appearance' });
  await select.click();
  await expect.element(page.getByRole('listbox')).toBeVisible();
  await expect.element(page.getByRole('option', { name: 'Unavailable' })).toHaveAttribute('aria-disabled', 'true');
  await expect.element(page.getByRole('option', { name: 'System' })).toHaveFocus();
  await userEvent.keyboard('{ArrowDown}');
  await expect.element(page.getByRole('option', { name: 'Dark' })).toHaveFocus();
  await userEvent.keyboard('{Enter}');
  await expect.element(page.getByRole('listbox')).not.toBeInTheDocument();
  await expect.element(select).toHaveTextContent('Dark');
  await expect.element(select).toHaveFocus();
});

it('keeps a busy dialog open on Escape and closes it once the operation finishes', async () => {
  function Settings() {
    const [open, setOpen] = useState(true);
    const [busy, setBusy] = useState(true);
    return open ? (
      <Modal title="Save settings" closeDisabled={busy} onClose={() => setOpen(false)}>
        <button onClick={() => setBusy(false)}>Finish saving</button>
      </Modal>
    ) : (
      <p>Settings saved</p>
    );
  }

  render(<Settings />);
  const dialog = page.getByRole('dialog', { name: 'Save settings' });
  await expect.element(dialog).toBeVisible();
  await expect.element(dialog.getByRole('button', { name: 'Close' })).toBeDisabled();
  await userEvent.keyboard('{Escape}');
  await expect.element(dialog).toBeVisible();
  await dialog.getByRole('button', { name: 'Finish saving' }).click();
  await expect.element(dialog.getByRole('button', { name: 'Close' })).toBeEnabled();
  await userEvent.keyboard('{Escape}');
  await expect.element(dialog).not.toBeInTheDocument();
  await expect.element(page.getByText('Settings saved')).toBeVisible();
});
