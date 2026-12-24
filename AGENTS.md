# usi-json-api

## Rust

- `Cargo.toml` `[lints.clippy]` denies `unwrap_used`, `expect_used`, and `dbg_macro`: propagate errors with `Result` and `?` instead of panicking.
- Use the `mcpls` MCP server for compiler-backed types, references, and diagnostics instead of guessing from text search.
- Follow the `rust-best-practices` skill when writing Rust and the `rust-review` skill when reviewing it.

## Rust project

- The post-edit hooks run `cargo clippy --all-features`, `cargo fmt --all`, `cargo sort`, and `taplo fmt Cargo.toml --option reorder_keys=true Cargo.toml`.
- Before finishing, run what CI runs: `taplo lint Cargo.toml`, `taplo fmt --check --option reorder_keys=true Cargo.toml`, `cargo fmt -- --check`, `cargo test --all-features`, and `cargo clippy --all-targets --all-features -- -D warnings`.
- After changing `src/usi.rs` or `docs/spec/session.qnt`, also run `npm ci --prefix docs/spec`, `npm --prefix docs/spec test`, `npm --prefix docs/spec run run` and `npm --prefix docs/spec run mbt` (Quint traces replayed against `UsiSession`).
- The Docker image is a glibc build on the `cc-debian13` distroless runtime; the binary runs from `/usr/local/bin/usi-json-api` with `/app` as the working directory.

## OpenTelemetry

- `src/main.rs` exports traces through `tracing-opentelemetry` and the OTLP gRPC exporter (`opentelemetry-otlp` with tonic); point it at an OpenTelemetry Collector with the standard `OTEL_EXPORTER_OTLP_ENDPOINT` / `OTEL_SERVICE_NAME` variables and filter logs with `RUST_LOG`.
- Rust OpenTelemetry traces are Beta. Keep the `SdkTracerProvider` alive for the whole run and call `provider.shutdown()` before exiting, or batched spans are lost.
- Docs: https://opentelemetry.io/docs/languages/rust/ (index for agents: https://opentelemetry.io/llms.txt).

## Docker

- `Dockerfile` builds the production image; `.github/workflows/build-and-push.yml` builds and pushes it on pushes to `main`.
- Follow the `docker-build-strategies` skill for multi-stage builds, layer caching, and `.dockerignore`.
- Follow the `docker-destructive-guardrails` skill: ask before running `docker system prune` or removing containers, images, volumes, or networks.
- Docker docs index for agents: https://docs.docker.com/llms.txt

## GitHub Actions

- Workflows live in `.github/workflows/`. Lint workflow changes with [`actionlint`](https://github.com/rhysd/actionlint) when it is installed. In private repositories, `.github/actionlint.yaml` declares the self-hosted ARC runner label (`arc-runner-*`) used by `runs-on`; keep the two in sync instead of switching `runs-on` to a hosted label.
- Follow the `github-actions-hardening` skill when writing or reviewing workflows: keep `permissions:` minimal and pass untrusted `${{ github.event.* }}` values through `env:` instead of interpolating them into `run:`.
- Inspect CI from the terminal with `gh pr checks`, or find a run with `gh run list` and read its failures with `gh run view <run-id> --log-failed` (the run ID is required outside an interactive terminal).
- GitHub docs index for agents: https://docs.github.com/llms.txt

## MCP servers

Configured in `.mcp.json` (read by Claude Code and OMP):

- `mcpls`: rust-analyzer over MCP (types, references, diagnostics, rename). Install: `rustup component add rust-analyzer && cargo install mcpls --version 0.9.1 --locked`

## Agent skills

Pinned copies in `.claude/skills/` (read by Claude Code and OMP):

- `rust-best-practices` (`morganlinton/BeautifulRust@b9718436d77ee7bcf17cdcb6aa27628feb95d97a`)
- `rust-review` (`morganlinton/BeautifulRust@b9718436d77ee7bcf17cdcb6aa27628feb95d97a`)
- `docker-build-strategies` (`docker/skills@v0.3.1`)
- `docker-destructive-guardrails` (`docker/skills@v0.3.1`)
- `github-actions-hardening` (`github/awesome-copilot@227949a7542a55d2155c00e7cdb998d9a0fee4f3`)
