import { ApiProblemError } from '../../lib/api/client';
import type { Problem } from '../../lib/ui/ProblemDetails.svelte';

export function toProblem(failure: unknown, title: string): Problem {
  return failure instanceof ApiProblemError
    ? failure.problem
    : {
        title,
        detail: failure instanceof Error ? failure.message : undefined,
      };
}

/**
 * Only a 4xx problem proves the request was refused. A 5xx answer, a dropped
 * connection or a timeout may still have been recorded, so the key is kept.
 */
export const isDefinitive = (failure: unknown) =>
  failure instanceof ApiProblemError &&
  typeof failure.status === 'number' &&
  failure.status >= 400 &&
  failure.status < 500;

export const dateTime = (value: string) =>
  new Intl.DateTimeFormat('en-GB', {
    dateStyle: 'medium',
    timeStyle: 'short',
  }).format(new Date(value));
