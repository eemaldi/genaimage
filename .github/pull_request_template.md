## Summary

<!-- Summarise the changes and their purpose. -->

## Linked issue

Closes #

## Validation

<!-- List the commands run and their results. Include GPU checks when available. -->

- `docker compose config --quiet`
- `docker compose -f compose.yaml config --format json | python3 scripts/check_compose_config.py`
- `python3 -m unittest discover -s scripts/tests -p 'test_*.py'`
- `docker compose build`
- `docker compose up -d` and `curl --fail http://127.0.0.1:8188/system_stats`

## Checklist

- [ ] Published ports bind to `127.0.0.1` only.
- [ ] ROCm/PyTorch base image, ComfyUI revision and Python dependencies remain pinned.
- [ ] User data remains in host-side `data/` mounts and is not deleted by `docker compose down`.
- [ ] Documentation and user-facing text use English (UK).
