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

/** A problem response is a definitive answer; anything else may still have been recorded. */
export const isDefinitive = (failure: unknown) =>
  failure instanceof ApiProblemError;

export const dateTime = (value: string) =>
  new Intl.DateTimeFormat('en-GB', {
    dateStyle: 'medium',
    timeStyle: 'short',
  }).format(new Date(value));
