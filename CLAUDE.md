@AGENTS.md

Follow the shared guidance above and read [ADR 0001](docs/adr/0001-target-architecture.md)
for the accepted target architecture.
For the assistant, read [ADR 0002](docs/adr/0002-guided-assistant-pipeline.md):
the guided pipeline (planned) in which the harness, not the LLM, makes the
structural choices.

The loopback server serves health, doctor, workflows, runs, batches (pinned runs
over a seed list or value grid), outputs, uploads, settings, setup, the
assistant and live events. It embeds the Svelte portal by default, which
includes the chat home (`#/`), dashboard (`#/dashboard`), generate, jobs, gallery, workflows, run detail, batch mode and batch view, models,
diagnostics, settings and setup wizard pages, and an assistant chat panel
available on every page. See
[setup](docs/setup.md) for source builds and
[portal development](README.md#portal-development) for Vite.

Inside a container with `GENAIMAGE_CONTAINER=1` the server may bind `0.0.0.0`;
publish ports on `127.0.0.1` only.
