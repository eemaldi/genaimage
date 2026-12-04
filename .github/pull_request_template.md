## Summary

<!-- Summarise the changes and their purpose. -->

## Linked issue

Closes #

## Validation

<!-- List the commands run and their results. -->

- `cargo fmt --all -- --check`
- `cargo test -p genaimage-bridge`
- `cargo clippy -p genaimage-bridge --all-targets -- -D warnings`
- `python3 -m unittest discover -s scripts/tests -p 'test_*.py'`
- `docker compose -f compose.yaml config --format json | python3 scripts/check_compose_config.py`
- `docker build --tag genaimage-bridge:local .`

## Checklist

- [ ] `cargo fmt --all -- --check`, `cargo test -p genaimage-bridge`, and `cargo clippy -p genaimage-bridge --all-targets -- -D warnings` pass, or any unrelated failure is explained.
- [ ] Documentation and user-facing text use English (UK).
- [ ] Forwarded requests remain unchanged, upstreams are local, and all host-published ports bind to `127.0.0.1`.
