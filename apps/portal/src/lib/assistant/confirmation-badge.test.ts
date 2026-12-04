import { expect, it } from 'vitest';
import { confirmationStatusBadge } from './card-utils';

it.each([
  ['pending', 'Pending', 'warning'],
  ['invoking', 'Running', 'info'],
  ['succeeded', 'Succeeded', 'success'],
  ['failed', 'Failed', 'danger'],
  ['rejected', 'Rejected', 'neutral'],
  ['expired', 'Expired', 'neutral'],
  ['outcome_unknown', 'Outcome unknown', 'warning'],
])('labels %s as %s with the %s tone', (status, label, tone) => {
  expect(confirmationStatusBadge(status)).toEqual({ label, tone });
});

it.each(['succeeded_maybe', 'toString', 'constructor'])(
  'shows unrecognised status %s verbatim and never as success',
  (status) => {
    expect(confirmationStatusBadge(status)).toEqual({
      label: status,
      tone: 'warning',
    });
  },
);
