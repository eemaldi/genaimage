import { api } from './api/client';
import type { components } from './api/schema';

export type BuildInfo = components['schemas']['BuildInfo'];

export const UPDATE_DOCS_URL =
  'https://github.com/eemaldi/genaimage/blob/main/docs/compose.md#updating';

let pending: Promise<BuildInfo | null> | undefined;

/** The running build, or null when the server did not report one. */
export function loadBuildInfo(refresh = false): Promise<BuildInfo | null> {
  if (refresh) pending = undefined;
  pending ??= (async () => {
    try {
      return (await api.health()).build ?? null;
    } catch {
      pending = undefined;
      return null;
    }
  })();
  return pending;
}

export function resetBuildInfo() {
  pending = undefined;
}
