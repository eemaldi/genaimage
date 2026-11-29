import type { components } from '../../lib/api/schema';

type Schemas = components['schemas'];
export type Spec = Schemas['CharacterSpec'];
export type SpecElement = Schemas['SpecElement'];
export type PaletteEntry = Schemas['PaletteEntry'];
export type View = Schemas['CharacterView'];
export type Category = Schemas['SpecElementCategory'];
export type Requirement = Schemas['SpecRequirement'];

export const categories: readonly Category[] = [
  'silhouette',
  'proportions',
  'anatomy',
  'clothing',
  'equipment',
  'materials',
  'colour',
  'other',
];
export const requirements: readonly { value: Requirement; label: string }[] = [
  { value: 'mandatory', label: 'Mandatory: must appear' },
  { value: 'flexible', label: 'Flexible: may vary' },
  { value: 'unspecified', label: 'Unspecified: not checked' },
];
export const views: readonly { value: View; label: string }[] = [
  { value: 'front', label: 'Front' },
  { value: 'side', label: 'Side' },
  { value: 'back', label: 'Back' },
  { value: 'three_quarter', label: 'Three-quarter' },
];

export const requirementLabel = (value: Requirement) =>
  requirements.find((item) => item.value === value)?.label.split(':')[0] ??
  value;
export const viewLabel = (value: View) =>
  views.find((item) => item.value === value)?.label ?? value;

/** An editor element. `fixed` marks an ID that must no longer follow the description. */
export type DraftElement = SpecElement & { fixed?: boolean };

export type Draft = {
  summary: string;
  elements: DraftElement[];
  palette: { name: string; hex: string; role: string }[];
  views: View[];
  style_notes: string;
};

export const emptyDraft = (): Draft => ({
  summary: '',
  elements: [],
  palette: [],
  views: [],
  style_notes: '',
});

export function toDraft(spec: Spec): Draft {
  return {
    summary: spec.summary,
    // Every element of a saved version keeps its ID for good.
    elements: (spec.elements ?? []).map((element) => ({
      ...element,
      fixed: true,
    })),
    palette: (spec.palette ?? []).map((entry) => ({
      name: entry.name,
      hex: entry.hex ?? '',
      role: entry.role ?? '',
    })),
    views: [...(spec.views ?? [])],
    style_notes: spec.style_notes ?? '',
  };
}

/** The exact text the user typed. Empty optional fields are left out, never trimmed. */
export function toSpec(draft: Draft): Spec {
  return {
    summary: draft.summary,
    elements: draft.elements.map(
      ({ id, category, description, requirement }) => ({
        id,
        category,
        description,
        requirement,
      }),
    ),
    palette: draft.palette.map((entry) => ({
      name: entry.name,
      ...(entry.hex ? { hex: entry.hex } : {}),
      ...(entry.role ? { role: entry.role } : {}),
    })),
    views: [...draft.views],
    ...(draft.style_notes ? { style_notes: draft.style_notes } : {}),
  };
}

export function sameSpec(left: Spec, right: Spec): boolean {
  return diffSpecs(left, right).length === 0;
}

const slug = /^[a-z0-9][a-z0-9_-]{0,47}$/;
const idMaxBytes = 48;
const hex = /^#[0-9a-fA-F]{6}$/;
const bytes = (text: string) => new TextEncoder().encode(text).length;

export type Problems = Record<string, string>;

/** Early, friendly checks. The server stays the authority and rejects the whole spec. */
export function draftProblems(draft: Draft): Problems {
  const found: Problems = {};
  if (!draft.summary.trim()) found.summary = 'Enter a summary.';
  else if (bytes(draft.summary) > 2000)
    found.summary = 'Keep the summary within 2,000 bytes.';
  if (bytes(draft.style_notes) > 4000)
    found.style_notes = 'Keep the notes within 4,000 bytes.';
  if (draft.elements.length > 64) found.elements = 'Use at most 64 elements.';
  if (draft.palette.length > 32) found.palette = 'Use at most 32 colours.';
  const seen = new Set<string>();
  draft.elements.forEach((element, index) => {
    if (!slug.test(element.id))
      found[`element.${index}.id`] =
        'Use 1 to 48 lowercase letters, digits, hyphens or underscores, starting with a letter or digit.';
    else if (seen.has(element.id))
      found[`element.${index}.id`] = 'This ID is used by another element.';
    seen.add(element.id);
    if (!element.description.trim())
      found[`element.${index}.description`] = 'Describe this element.';
    else if (bytes(element.description) > 1000)
      found[`element.${index}.description`] =
        'Keep the description within 1,000 bytes.';
  });
  draft.palette.forEach((entry, index) => {
    if (!entry.name.trim())
      found[`palette.${index}.name`] = 'Name this colour.';
    else if (bytes(entry.name) > 64 || /[\r\n]/.test(entry.name))
      found[`palette.${index}.name`] = 'Use one line of at most 64 bytes.';
    if (entry.hex && !hex.test(entry.hex))
      found[`palette.${index}.hex`] = 'Use a colour such as #aa3322.';
    if (bytes(entry.role) > 64 || /[\r\n]/.test(entry.role))
      found[`palette.${index}.role`] = 'Use one line of at most 64 bytes.';
  });
  return found;
}

const idWords = 4;

/** A readable slug of a description: ASCII words only, never more than `idWords` of them. */
export function slugOf(text: string): string {
  return text
    .normalize('NFKD')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, ' ')
    .trim()
    .split(' ')
    .filter(Boolean)
    .slice(0, idWords)
    .join('-');
}

const withinBytes = (id: string, room: number) =>
  id.slice(0, room).replace(/[-_]+$/, '');

/**
 * IDs for the elements that still follow their description: the category plus a
 * short slug of it, unique within the spec. A fixed element keeps its ID, and
 * the result depends only on the elements before it, so it never oscillates.
 */
export function derivedElementIds(elements: readonly DraftElement[]): string[] {
  const taken = new Set(
    elements.filter(({ fixed }) => fixed).map(({ id }) => id),
  );
  return elements.map((element) => {
    if (element.fixed) return element.id;
    const base = withinBytes(
      [element.category, slugOf(element.description)].filter(Boolean).join('-'),
      idMaxBytes,
    );
    let id = base;
    for (let n = 2; taken.has(id); n++) {
      const suffix = `-${n}`;
      id = withinBytes(base, idMaxBytes - suffix.length) + suffix;
    }
    taken.add(id);
    return id;
  });
}

export type Change = {
  area: 'summary' | 'element' | 'palette' | 'views' | 'style_notes';
  kind: 'added' | 'removed' | 'changed';
  label: string;
  before?: string;
  after?: string;
};

const elementLabel = (element: SpecElement) => {
  const text = element.description.trim().replace(/\s+/g, ' ');
  const short = text.length > 60 ? `${text.slice(0, 59)}…` : text;
  return short ? `${short} (${element.id})` : element.id;
};
const describeElement = (element: SpecElement) =>
  `${requirementLabel(element.requirement)} · ${element.category} · ${element.description}`;
const describeColour = (entry: PaletteEntry) =>
  [entry.hex, entry.role].filter(Boolean).join(' · ') || 'no colour value';

/** A readable difference by element ID and colour name, never by position. */
export function diffSpecs(before: Spec, after: Spec): Change[] {
  const changes: Change[] = [];
  if (before.summary !== after.summary)
    changes.push({
      area: 'summary',
      kind: 'changed',
      label: 'Summary',
      before: before.summary,
      after: after.summary,
    });
  const oldElements = new Map((before.elements ?? []).map((e) => [e.id, e]));
  const newElements = new Map((after.elements ?? []).map((e) => [e.id, e]));
  for (const [id, element] of newElements) {
    const old = oldElements.get(id);
    if (!old)
      changes.push({
        area: 'element',
        kind: 'added',
        label: elementLabel(element),
        after: describeElement(element),
      });
    else if (describeElement(old) !== describeElement(element))
      changes.push({
        area: 'element',
        kind: 'changed',
        label: elementLabel(element),
        before: describeElement(old),
        after: describeElement(element),
      });
  }
  for (const [id, element] of oldElements)
    if (!newElements.has(id))
      changes.push({
        area: 'element',
        kind: 'removed',
        label: elementLabel(element),
        before: describeElement(element),
      });
  const oldColours = new Map((before.palette ?? []).map((e) => [e.name, e]));
  const newColours = new Map((after.palette ?? []).map((e) => [e.name, e]));
  for (const [name, entry] of newColours) {
    const old = oldColours.get(name);
    if (!old)
      changes.push({
        area: 'palette',
        kind: 'added',
        label: name,
        after: describeColour(entry),
      });
    else if (describeColour(old) !== describeColour(entry))
      changes.push({
        area: 'palette',
        kind: 'changed',
        label: name,
        before: describeColour(old),
        after: describeColour(entry),
      });
  }
  for (const [name, entry] of oldColours)
    if (!newColours.has(name))
      changes.push({
        area: 'palette',
        kind: 'removed',
        label: name,
        before: describeColour(entry),
      });
  const oldViews = (before.views ?? []).map(viewLabel).join(', ') || 'none';
  const newViews = (after.views ?? []).map(viewLabel).join(', ') || 'none';
  const sortedViews = (spec: Spec) => [...(spec.views ?? [])].sort().join();
  if (sortedViews(before) !== sortedViews(after))
    changes.push({
      area: 'views',
      kind: 'changed',
      label: 'Views',
      before: oldViews,
      after: newViews,
    });
  if ((before.style_notes ?? '') !== (after.style_notes ?? ''))
    changes.push({
      area: 'style_notes',
      kind: 'changed',
      label: 'Style notes',
      before: before.style_notes ?? '',
      after: after.style_notes ?? '',
    });
  return changes;
}
