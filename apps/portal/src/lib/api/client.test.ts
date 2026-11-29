import { describe, expect, it, vi } from 'vitest';
import {
  ApiHttpError,
  ApiNetworkError,
  ApiProblemError,
  ApiResponseError,
  BindingFloat,
  createApiClient,
  type SubmitBatchRequest,
  outputMediaUrl,
  outputThumbnailUrl,
  workflowThumbnailUrl,
} from './client';

const mockFetch = () => vi.fn<typeof fetch>();

describe('portal API client', () => {
  it('preserves problem details, settings errors and other extensions', async () => {
    const problem = {
      status: 422,
      type: 'about:blank',
      title: 'Unprocessable Entity',
      detail: 'Settings are invalid.',
      instance: '/api/v1/settings',
      recovery: 'Correct the highlighted settings.',
      errors: [{ key: 'endpoint', reason: 'Required' }],
      future_extension: 'preserved',
    };
    const fetcher = mockFetch().mockResolvedValue(
      new Response(JSON.stringify(problem), {
        status: 422,
        headers: { 'Content-Type': 'application/problem+json; charset=utf-8' },
      }),
    );
    const result = createApiClient(fetcher).putSettings({});
    await expect(result).rejects.toBeInstanceOf(ApiProblemError);
    const { future_extension: _extension, ...fields } = problem;
    await expect(result).rejects.toMatchObject({ ...fields, problem });
  });

  it.each(['text/html', 'application/problem+json'])(
    'maps an unusable error response (%s)',
    async (contentType) => {
      const fetcher = mockFetch().mockResolvedValue(
        new Response('<h1>Unavailable</h1>', {
          status: 503,
          headers: { 'Content-Type': contentType },
        }),
      );
      const result = createApiClient(fetcher).health();
      await expect(result).rejects.toBeInstanceOf(ApiHttpError);
      await expect(result).rejects.toMatchObject({
        status: 503,
        message: expect.stringContaining('local GenAImage server'),
      });
    },
  );

  it('does not retry an ambiguous submission and gives reconciliation guidance', async () => {
    const cause = new TypeError('Disconnected');
    const fetcher = mockFetch().mockRejectedValue(cause);
    const result = createApiClient(fetcher).createRun(
      { workflow: 'portrait' },
      'test-key',
    );
    await expect(result).rejects.toBeInstanceOf(ApiNetworkError);
    await expect(result).rejects.toMatchObject({
      cause,
      message: expect.stringContaining('reconcile'),
    });
    expect(fetcher).toHaveBeenCalledTimes(1);
  });

  it('preserves resolved graph integrity and entity metadata', async () => {
    const fetcher = mockFetch().mockResolvedValue(
      new Response('{"seed":18446744073709551615}', {
        headers: {
          'X-Genaimage-Workflow-Integrity': 'verified',
          ETag: '"abc"',
        },
      }),
    );
    await expect(
      createApiClient(fetcher).getResolvedWorkflow('run'),
    ).resolves.toEqual({
      graph: { seed: 18446744073709551615n },
      integrity: 'verified',
      etag: '"abc"',
    });
  });

  it('distinguishes a successful response with invalid JSON from an HTTP error', async () => {
    const fetcher = mockFetch().mockResolvedValue(
      new Response('<html></html>'),
    );
    await expect(createApiClient(fetcher).health()).rejects.toBeInstanceOf(
      ApiResponseError,
    );
  });

  it('propagates aborts during fetch and response reading, and skips pre-aborted fetches', async () => {
    const reason = new DOMException('Cancelled', 'AbortError');
    const fetcher = mockFetch().mockRejectedValueOnce(reason);
    const api = createApiClient(fetcher);
    const signal = AbortSignal.abort(reason);
    await expect(api.health({ signal })).rejects.toBe(reason);
    expect(fetcher).not.toHaveBeenCalled();
    await expect(api.health()).rejects.toBe(reason);
    const response = new Response('{}');
    vi.spyOn(response, 'json').mockRejectedValueOnce(reason);
    fetcher.mockResolvedValueOnce(response);
    await expect(api.health()).rejects.toBe(reason);
  });

  it('encodes query and path parameters and forwards the signal', async () => {
    const fetcher = mockFetch().mockResolvedValueOnce(
      Response.json({ outputs: [] }),
    );
    const signal = new AbortController().signal;
    await createApiClient(fetcher).listOutputs(
      { workflow: 'one & two', cursor: 'a+=/', limit: 0, tag: undefined },
      { signal },
    );
    expect(fetcher).toHaveBeenCalledWith(
      '/api/v1/outputs?workflow=one+%26+two&cursor=a%2B%3D%2F&limit=0',
      expect.objectContaining({ method: 'GET', signal }),
    );
    expect(outputMediaUrl('a/#?')).toBe('/api/v1/outputs/a%2F%23%3F');
    expect(outputThumbnailUrl('a/#?', 256)).toBe(
      '/api/v1/outputs/a%2F%23%3F/thumbnail?size=256',
    );
    expect(workflowThumbnailUrl('a/#?')).toBe(
      '/api/v1/workflows/a%2F%23%3F/thumbnail',
    );
  });

  it.each([200, 202])(
    'builds a keyed JSON submission and accepts HTTP %s',
    async (status) => {
      const fetcher = mockFetch().mockResolvedValueOnce(
        Response.json({ id: 'run-1' }, { status }),
      );
      const body = { workflow: 'portrait', parameters: { seed: 42 } };
      await expect(
        createApiClient(fetcher).createRun(body, 'test-key'),
      ).resolves.toEqual({ id: 'run-1' });
      const [url, init] = fetcher.mock.calls[0];
      expect(url).toBe('/api/v1/runs');
      expect(init).toMatchObject({
        method: 'POST',
        redirect: 'error',
        body: JSON.stringify(body),
      });
      expect(new Headers(init?.headers).get('Idempotency-Key')).toBe(
        'test-key',
      );
      expect(new Headers(init?.headers).get('Content-Type')).toBe(
        'application/json',
      );
    },
  );

  it('loads output annotations and sends one bodyless review request', async () => {
    const annotation = {
      id: 1,
      output_id: 'output/#?',
      run_id: 'run-1',
      kind: 'vision_review',
      model: 'vision-local-v1',
      created_at: '2026-03-01T10:15:00Z',
      caption: 'A quiet coast.',
      adherence_critique: 'The horizon is slightly high.',
      tags: ['coast'],
      prompt: 'Review the output.',
      raw_response: '{"caption":"A quiet coast."}',
    };
    const fetcher = mockFetch()
      .mockResolvedValueOnce(Response.json({ annotations: [annotation] }))
      .mockResolvedValueOnce(Response.json(annotation));
    const signal = new AbortController().signal;
    const client = createApiClient(fetcher);

    await expect(
      client.getOutputAnnotations('output/#?', { signal }),
    ).resolves.toEqual({ annotations: [annotation] });
    await expect(client.reviewOutput('output/#?', { signal })).resolves.toEqual(
      annotation,
    );

    expect(fetcher).toHaveBeenCalledTimes(2);
    expect(fetcher.mock.calls[0]).toMatchObject([
      '/api/v1/outputs/output%2F%23%3F/annotations',
      { method: 'GET', signal },
    ]);
    const [url, init] = fetcher.mock.calls[1];
    expect(url).toBe('/api/v1/outputs/output%2F%23%3F/review');
    expect(init).toMatchObject({ method: 'POST', signal });
    expect(init?.body).toBeUndefined();
    expect(new Headers(init?.headers).has('Content-Type')).toBe(false);
  });

  it.each([200, 201])(
    'sends one bodyless keyed re-run (HTTP %s)',
    async (status) => {
      const fetcher = mockFetch().mockResolvedValueOnce(
        Response.json({ id: 'new', rerun_of: 'a/#?' }, { status }),
      );
      const signal = new AbortController().signal;
      await expect(
        createApiClient(fetcher).rerunRun('a/#?', 'key', { signal }),
      ).resolves.toEqual({ id: 'new', rerun_of: 'a/#?' });
      expect(fetcher).toHaveBeenCalledTimes(1);
      const [url, init] = fetcher.mock.calls[0];
      expect(url).toBe('/api/v1/runs/a%2F%23%3F/rerun');
      expect(init).toMatchObject({ method: 'POST', redirect: 'error', signal });
      expect(init?.body).toBeUndefined();
      expect(new Headers(init?.headers).get('Idempotency-Key')).toBe('key');
      expect(new Headers(init?.headers).has('Content-Type')).toBe(false);
    },
  );

  it('does not retry a re-run after a conflict or an ambiguous network error', async () => {
    const problem = {
      status: 409,
      type: 'urn:genaimage:problem:rerun-mismatch',
      title: 'Conflict',
      detail: 'The re-run cannot be verified.',
      recovery: 'Use Remix.',
    };
    const fetcher = mockFetch()
      .mockResolvedValueOnce(
        Response.json(problem, {
          status: 409,
          headers: { 'Content-Type': 'application/problem+json' },
        }),
      )
      .mockRejectedValue(new TypeError('Disconnected'));
    const api = createApiClient(fetcher);
    await expect(api.rerunRun('original', 'key')).rejects.toMatchObject({
      problem,
    });
    expect(fetcher).toHaveBeenCalledTimes(1);
    await expect(api.rerunRun('original', 'key')).rejects.toBeInstanceOf(
      ApiNetworkError,
    );
    expect(fetcher).toHaveBeenCalledTimes(2);
  });

  it('round-trips the settings ETag and selects the probe service', async () => {
    const body = { settings: {}, config_file: '/config', restart_required: [] };
    const fetcher = mockFetch()
      .mockResolvedValueOnce(
        Response.json(body, { headers: { ETag: '"rev1"' } }),
      )
      .mockResolvedValueOnce(
        Response.json(body, { headers: { ETag: '"rev2"' } }),
      )
      .mockResolvedValueOnce(
        Response.json({ comfyui: 'not_configured', llm: 'ok' }),
      );
    const client = createApiClient(fetcher);
    const snapshot = await client.getSettingsWithRevision();
    expect(snapshot.etag).toBe('"rev1"');
    await client.putSettingsWithRevision(
      { 'llm.text_model': 'local' },
      snapshot.etag,
    );
    expect(new Headers(fetcher.mock.calls[1][1]?.headers).get('If-Match')).toBe(
      '"rev1"',
    );
    await client.testSettings({}, { service: 'llm', ifMatch: snapshot.etag });
    expect(fetcher.mock.calls[2][0]).toBe('/api/v1/settings/test?service=llm');
    expect(new Headers(fetcher.mock.calls[2][1]?.headers).get('If-Match')).toBe(
      '"rev1"',
    );
    fetcher.mockResolvedValueOnce(Response.json(body));
    await expect(client.getSettingsWithRevision()).rejects.toBeInstanceOf(
      ApiResponseError,
    );
  });

  it('sends uploads as multipart and lets the browser set the boundary', async () => {
    const fetcher = mockFetch().mockResolvedValueOnce(
      Response.json({ id: 'upload-1' }, { status: 201 }),
    );
    const file = new File(['fake image'], 'example.png', { type: 'image/png' });
    await createApiClient(fetcher).upload(file);
    const [url, init] = fetcher.mock.calls[0];
    expect(url).toBe('/api/v1/uploads');
    expect(init?.method).toBe('POST');
    expect((init?.body as FormData).get('file')).toBe(file);
    expect(new Headers(init?.headers).has('Content-Type')).toBe(false);
  });

  describe('startModelPull', () => {
    const pullBody = { id: 'p1', name: 'm', state: 'running', sequence: 1 };
    const conflict = (headers: Record<string, string>) =>
      new Response(
        JSON.stringify({
          type: 'about:blank',
          title: 'Conflict',
          status: 409,
          detail: 'Busy.',
          recovery: 'Wait.',
        }),
        {
          status: 409,
          headers: { 'Content-Type': 'application/problem+json', ...headers },
        },
      );

    it('posts once and returns the pull', async () => {
      const fetcher = mockFetch().mockResolvedValue(
        Response.json(pullBody, { status: 202 }),
      );
      const result = await createApiClient(fetcher).startModelPull('m');
      expect(result).toEqual({ pull: pullBody, existingId: undefined });
      expect(fetcher).toHaveBeenCalledTimes(1);
      expect(fetcher.mock.calls[0][1]?.method).toBe('POST');
    });

    it('does not retry after an error', async () => {
      const fetcher = mockFetch().mockRejectedValue(new TypeError('down'));
      await expect(
        createApiClient(fetcher).startModelPull('m'),
      ).rejects.toBeInstanceOf(ApiNetworkError);
      expect(fetcher).toHaveBeenCalledTimes(1);
    });

    it('returns the existing ID from the Location of a 409', async () => {
      const fetcher = mockFetch().mockResolvedValue(
        conflict({ Location: '/api/v1/models/llm/pulls/p9' }),
      );
      expect(await createApiClient(fetcher).startModelPull('m')).toEqual({
        pull: undefined,
        existingId: 'p9',
      });
      expect(fetcher).toHaveBeenCalledTimes(1);
    });

    it('rethrows a 409 without a Location', async () => {
      const fetcher = mockFetch().mockResolvedValue(conflict({}));
      await expect(
        createApiClient(fetcher).startModelPull('m'),
      ).rejects.toMatchObject({ status: 409 });
    });

    it('leaves other callers unaffected by the inspect hook', async () => {
      const fetcher = mockFetch().mockResolvedValue(
        conflict({ Location: '/api/v1/models/llm/pulls/p9' }),
      );
      await expect(createApiClient(fetcher).health()).rejects.toMatchObject({
        status: 409,
      });
    });
  });

  describe('batch numbers', () => {
    const body = {
      workflow: 'portrait',
      workflow_revision: 'rev-1',
      parameters: { cfg: new BindingFloat(2), bias: new BindingFloat(-0) },
      sweep: {
        seeds: { parameter: 'seed', values: [18446744073709551615n, 7] },
      },
      max_items: 2,
    } as unknown as SubmitBatchRequest;
    const wire = `{"workflow":"portrait","workflow_revision":"rev-1","parameters":{"cfg":2.0,"bias":-0.0},"sweep":{"seeds":{"parameter":"seed","values":[18446744073709551615,7]}},"max_items":2}`;

    it('sends the reviewed batch with its idempotency key and exact bytes', async () => {
      const fetcher = mockFetch().mockResolvedValue(
        new Response(
          '{"id":"batch-1","parameters":{"cfg":2.0},"items":[{"index":0,"parameters":{"seed":18446744073709551615}}]}',
          { headers: { 'Content-Type': 'application/json' } },
        ),
      );
      const created = await createApiClient(fetcher).createBatch(body, 'key-1');
      const [url, init] = fetcher.mock.calls[0];
      expect(url).toBe('/api/v1/batches');
      expect(init?.method).toBe('POST');
      expect((init?.headers as Headers).get('Idempotency-Key')).toBe('key-1');
      expect(init?.body).toBe(wire);
      expect(created.id).toBe('batch-1');
      expect(created.items[0].parameters.seed).toBe(18446744073709551615n);
      expect(created.parameters.cfg).toBeInstanceOf(BindingFloat);
    });

    it('reads a preview with exact seeds and decimal floats', async () => {
      const fetcher = mockFetch().mockResolvedValue(
        new Response(
          '{"item_count":1,"max_items":2,"max_items_cap":256,"workflow_revision":"rev-1","items":[{"index":0,"sweep_values":{"seed":18446744073709551615},"parameters":{"cfg":2.0,"seed":18446744073709551615},"effective_parameters":{"cfg":2.0}}]}',
          { headers: { 'Content-Type': 'application/json' } },
        ),
      );
      const preview = await createApiClient(fetcher).previewBatch(body);
      expect(fetcher.mock.calls[0][0]).toBe('/api/v1/batches/preview');
      const [item] = preview.items;
      expect(item.sweep_values.seed).toBe(18446744073709551615n);
      expect(item.parameters.seed).toBe(18446744073709551615n);
      expect(item.parameters.cfg).toBeInstanceOf(BindingFloat);
      expect((item.parameters.cfg as BindingFloat).value).toBe(2);
      expect(String(item.parameters.cfg)).toBe('2.0');
    });
  });
});

describe('character client calls', () => {
  const json = (body: unknown, status = 200) =>
    new Response(JSON.stringify(body), {
      status,
      headers: { 'Content-Type': 'application/json' },
    });

  it('sends the idempotency key and the exact body of every write', async () => {
    const fetcher = mockFetch().mockImplementation(async () => json({}, 201));
    const client = createApiClient(fetcher);
    const spec = { summary: 'A pilot', elements: [], palette: [], views: [] };
    await client.createCharacter({ name: 'Mira', spec }, 'key-1');
    await client.createCharacterSpec(
      'char-1',
      { based_on: 2, spec, note: 'n' },
      'key-2',
    );
    await client.addCharacterReference(
      'char-1',
      { upload_id: `sha256:${'a'.repeat(64)}`, role: 'sketch' },
      'key-3',
    );
    await client.recordCharacterDecision(
      'char-1',
      { output_id: 'run-1:0', spec_version: 3, decision: 'approved' },
      'key-4',
    );
    const calls = fetcher.mock.calls.map(([url, init]) => ({
      url,
      method: init?.method,
      key: new Headers(init?.headers).get('Idempotency-Key'),
      body: init?.body,
    }));
    expect(calls).toEqual([
      {
        url: '/api/v1/characters',
        method: 'POST',
        key: 'key-1',
        body: JSON.stringify({ name: 'Mira', spec }),
      },
      {
        url: '/api/v1/characters/char-1/specs',
        method: 'POST',
        key: 'key-2',
        body: JSON.stringify({ based_on: 2, spec, note: 'n' }),
      },
      {
        url: '/api/v1/characters/char-1/references',
        method: 'POST',
        key: 'key-3',
        body: `{"upload_id":"sha256:${'a'.repeat(64)}","role":"sketch"}`,
      },
      {
        url: '/api/v1/characters/char-1/decisions',
        method: 'POST',
        key: 'key-4',
        body: '{"output_id":"run-1:0","spec_version":3,"decision":"approved"}',
      },
    ]);
  });

  it('removes a reference without a body and reads versions by number', async () => {
    const fetcher = mockFetch().mockImplementation(async () => json({}));
    const client = createApiClient(fetcher);
    await client.removeCharacterReference('char-1', 'ref-1');
    await client.getCharacterSpec('char-1', 12);
    await client.listCharacterOutputs('char-1', {
      state: 'approved',
      spec_version: 2,
      limit: 24,
    });
    expect(fetcher.mock.calls[0][0]).toBe(
      '/api/v1/characters/char-1/references/ref-1/remove',
    );
    expect(fetcher.mock.calls[0][1]?.body).toBeUndefined();
    expect(fetcher.mock.calls[1][0]).toBe('/api/v1/characters/char-1/specs/12');
    expect(fetcher.mock.calls[2][0]).toBe(
      '/api/v1/characters/char-1/outputs?state=approved&spec_version=2&limit=24',
    );
  });

  it('keeps the conflict version on a problem response', async () => {
    const problem = {
      status: 409,
      type: 'urn:genaimage:problem:character-spec-conflict',
      title: 'Conflict',
      detail: 'Version 3 exists.',
      recovery: 'Rebase.',
      latest: 3,
    };
    const fetcher = mockFetch().mockResolvedValue(
      new Response(JSON.stringify(problem), {
        status: 409,
        headers: { 'Content-Type': 'application/problem+json' },
      }),
    );
    await expect(
      createApiClient(fetcher).createCharacterSpec(
        'char-1',
        { based_on: 1, spec: { summary: 'x' } },
        'k',
      ),
    ).rejects.toMatchObject({ problem: { latest: 3 } });
  });

  it('reads effective values with their wire spelling when asked', async () => {
    const fetcher = mockFetch().mockResolvedValue(
      new Response(
        '{"revision":"r","valid":true,"parameter_errors":[],"node_check":{"status":"available"},"effective_values":[{"parameter":"cfg","value":7.0,"source":"default"},{"parameter":"seed","value":18446744073709551615,"source":"user"}]}',
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    );
    const result = await createApiClient(fetcher).validateWorkflow(
      'w',
      { parameters: {} },
      { exactResponse: true },
    );
    const [cfg, seed] = result.effective_values!;
    expect(cfg.value).toBeInstanceOf(BindingFloat);
    expect(String(cfg.value)).toBe('7.0');
    expect(seed.value).toBe(18446744073709551615n);
  });
});
