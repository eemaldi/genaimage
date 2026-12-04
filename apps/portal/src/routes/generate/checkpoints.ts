import type { components } from '../../lib/api/schema';

type Profile = components['schemas']['CheckpointProfileRef'];

export type InstalledCheckpoints = {
  names: string[];
  profiles: Record<string, Profile[]>;
  refreshNote: string;
};

export function installedCheckpoints(
  response: components['schemas']['CheckpointsResponse'],
): InstalledCheckpoints {
  return {
    names: response.checkpoints,
    profiles: response.profiles ?? {},
    refreshNote: response.refresh_note,
  };
}

export function notInstalledError(
  installed: InstalledCheckpoints | undefined,
  value: unknown,
): string | undefined {
  if (typeof value !== 'string' || !value || !installed) return;
  return installed.names.includes(value)
    ? undefined
    : 'This checkpoint is not installed in ComfyUI. Choose an installed checkpoint.';
}
