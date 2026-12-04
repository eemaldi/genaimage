FROM docker.io/library/rust:1.100-bookworm@sha256:75d26c23c24cc6ea1cdabf0714a6bff8fd7bf3248716043fd7ae86dac7f41b94 AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates/genaimage-bridge crates/genaimage-bridge
RUN cargo build --release --locked -p genaimage-bridge

FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f
COPY --from=build /src/target/release/genaimage-bridge /usr/local/bin/genaimage-bridge
ENV GENAIMAGE_CONTAINER=1 \
    BRIDGE_HOST=0.0.0.0 \
    BRIDGE_PORT=8190
EXPOSE 8190
USER 65532:65532
HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=3 \
    CMD ["/usr/local/bin/genaimage-bridge", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/genaimage-bridge"]
