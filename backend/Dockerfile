FROM rust:1.100.0-alpine@sha256:8d0e82abfdf9a38071e07cabc5afba4ddbe077631a80e4e742a760c38beadc33 AS toolchain
WORKDIR /backend
COPY rust-toolchain.toml ./
RUN rustup show active-toolchain

FROM toolchain AS skeleton
COPY . /source
RUN cd /source \
    && for manifest in Cargo.toml Cargo.lock rust-toolchain.toml $(find libs services -name Cargo.toml); do \
         mkdir -p "/skeleton/$(dirname "$manifest")" && cp "$manifest" "/skeleton/$manifest"; \
       done \
    && for crate in $(find libs services -name Cargo.toml -exec dirname {} \;); do \
         mkdir -p "/skeleton/$crate/src"; \
         if [ -f "$crate/src/lib.rs" ]; then : >"/skeleton/$crate/src/lib.rs"; fi; \
         if [ -f "$crate/src/main.rs" ]; then echo 'fn main() {}' >"/skeleton/$crate/src/main.rs"; fi; \
       done

FROM toolchain AS build
COPY --from=skeleton /skeleton/ ./
RUN cargo build --release --locked --workspace
COPY . .
RUN find libs services -name '*.rs' -exec touch {} + \
    && cargo build --release --locked --workspace

FROM build AS binary
ARG SERVICE
RUN test -n "$SERVICE" || { echo "Build with --build-arg SERVICE=<directory under backend/services>" >&2; exit 1; } \
    && test -f "services/$SERVICE/Cargo.toml" || { echo "backend/services/$SERVICE holds no crate" >&2; exit 1; } \
    && cp "target/release/$SERVICE" /service

FROM busybox:1.38.0-musl@sha256:80e38f9a1b39188b8bdb28879178edb322a4402b081a9aedda1924609decd6f6 AS busybox

FROM gcr.io/distroless/static-debian13:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5
COPY --from=busybox /bin/busybox /busybox
COPY --from=binary /service /service
LABEL jaypay.logs=stdout
USER 10001:10001
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=5s --start-period=10s --retries=6 \
    CMD ["/busybox", "wget", "-q", "-O", "/dev/null", "http://127.0.0.1:9080/actuator/health"]
ENTRYPOINT ["/service"]
