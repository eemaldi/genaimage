import { writable } from 'svelte/store';

const key = 'genaimage.show-advanced';

function read() {
  try {
    return localStorage.getItem(key) === 'true';
  } catch {
    return false;
  }
}

export const showAdvanced = writable(read());

export function setShowAdvanced(value: boolean) {
  showAdvanced.set(value);
  try {
    localStorage.setItem(key, String(value));
  } catch {
    /* Keep the in-memory preference if storage is unavailable. */
  }
}

export function advancedSummary(label: string, count: number, shown: boolean) {
  return shown ? `${label} (${count})` : `${label} (${count} hidden)`;
}
