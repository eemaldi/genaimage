import { screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';

export async function openMore(
  user: Pick<typeof userEvent, 'click'> = userEvent,
) {
  const toggle = screen.getByRole('button', { name: /^More/ });
  if (toggle.getAttribute('aria-expanded') !== 'true') await user.click(toggle);
}
