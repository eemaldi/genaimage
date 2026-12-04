import type { components } from '../../lib/api/schema';

type Health = components['schemas']['HealthResponse'];

export type Checkpoints =
  | { state: 'loading' }
  | { state: 'failed' }
  | { state: 'loaded'; count: number };

export type Reason = { text: string; href: string; fix: string };

export type Readiness =
  | { state: 'ready'; reasons: [] }
  | { state: 'action'; reasons: Reason[] }
  | { state: 'unknown'; reasons: Reason[] }
  | { state: 'checking'; reasons: [] };

type ServiceStatus = 'ok' | 'unavailable' | 'not_configured' | 'unknown';

const known = new Set<string>(['ok', 'unavailable', 'not_configured']);
const normalise = (status: string): ServiceStatus =>
  known.has(status) ? (status as ServiceStatus) : 'unknown';

const services: {
  name: string;
  status: (health: Health) => string;
  unavailable: Reason;
  notConfigured: Reason;
}[] = [
  {
    name: 'GenAImage',
    status: (health) => health.self,
    unavailable: {
      text: 'GenAImage reports a problem.',
      href: '#/diagnostics',
      fix: 'Run diagnostics',
    },
    notConfigured: {
      text: 'GenAImage is not configured.',
      href: '#/setup',
      fix: 'Open setup',
    },
  },
  {
    name: 'ComfyUI',
    status: (health) => health.image_backend,
    unavailable: {
      text: 'ComfyUI is not reachable, so nothing can be generated.',
      href: '#/diagnostics',
      fix: 'Run diagnostics',
    },
    notConfigured: {
      text: 'ComfyUI is not configured.',
      href: '#/setup',
      fix: 'Open setup',
    },
  },
  {
    name: 'Text model',
    status: (health) => health.llm,
    unavailable: {
      text: 'The text model service is not reachable, so the assistant cannot answer.',
      href: '#/diagnostics',
      fix: 'Run diagnostics',
    },
    notConfigured: {
      text: 'No text model is configured for the assistant.',
      href: '#/settings',
      fix: 'Open settings',
    },
  },
];

const unverified = (what: string): Reason => ({
  text: `${what} could not be verified.`,
  href: '#/diagnostics',
  fix: 'Run diagnostics',
});

export function assessReadiness(
  health: Health | null,
  healthFailed: boolean,
  checkpoints: Checkpoints,
): Readiness {
  if (healthFailed)
    return {
      state: 'unknown',
      reasons: [unverified('The state of GenAImage')],
    };
  if (!health) return { state: 'checking', reasons: [] };

  const actions: Reason[] = [];
  const unknowns: Reason[] = [];
  for (const service of services) {
    const status = normalise(service.status(health));
    if (status === 'unavailable') actions.push(service.unavailable);
    else if (status === 'not_configured') actions.push(service.notConfigured);
    else if (status === 'unknown') unknowns.push(unverified(service.name));
  }
  if (checkpoints.state === 'loaded' && checkpoints.count === 0)
    actions.push({
      text: 'No checkpoint is installed in ComfyUI.',
      href: '#/models',
      fix: 'Open models',
    });
  else if (checkpoints.state === 'failed' && !actions.length)
    unknowns.push(unverified('The installed checkpoints'));

  if (actions.length) return { state: 'action', reasons: actions };
  if (unknowns.length) return { state: 'unknown', reasons: unknowns };
  if (checkpoints.state === 'loading')
    return { state: 'checking', reasons: [] };
  return { state: 'ready', reasons: [] };
}
