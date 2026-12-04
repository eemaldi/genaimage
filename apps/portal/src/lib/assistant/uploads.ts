import { api } from '../api/client';
import type { components } from '../api/schema';

export type UploadRecord = components['schemas']['UploadResponse'];

const uploadId = /^sha256:[0-9a-f]{64}$/;
const records = new Map<string, Promise<UploadRecord | undefined>>();

export const isUploadId = (value: unknown): value is string =>
  typeof value === 'string' && uploadId.test(value);

/** The server's record of an upload; undefined when the server cannot name it. */
export function uploadRecord(id: string): Promise<UploadRecord | undefined> {
  let record = records.get(id);
  if (!record) {
    record = api.getUpload(id).catch(() => {
      records.delete(id);
      return undefined;
    });
    records.set(id, record);
  }
  return record;
}
