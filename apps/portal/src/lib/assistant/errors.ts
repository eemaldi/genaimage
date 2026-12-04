const contextWindow =
  /context (window|length|size)|maximum context|exceeds? the (available )?context|prompt is too long|too many tokens|num_ctx|n_ctx/i;
const sizedByTheServer = /llm\.context_window|Nothing was sent/;

export type ExplainedError = { text: string; raw?: string };

/**
 * A reply failure in plain words. The server's own context-window message
 * already names its fix and is shown as written; a model server's raw
 * message is explained and kept available.
 */
export function explainError(raw: string): ExplainedError {
  if (!contextWindow.test(raw) || sizedByTheServer.test(raw))
    return { text: raw };
  return {
    text: 'This conversation no longer fits the text model’s context window, so the reply could not be completed. Start a new conversation, or raise the model’s context length (for Ollama, set OLLAMA_CONTEXT_LENGTH or num_ctx, then restart it).',
    raw,
  };
}
