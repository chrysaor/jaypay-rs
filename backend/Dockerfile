FROM rust:1.100.1-alpine@sha256:18f976945a72e7862f00f6aa3b3c96e4abb0db4316dbb098498b0eb1b936c915 AS toolchain
RUN apk add --no-cache bash g++ make
WORKDIR /backend
COPY rust-toolchain.toml ./
RUN rustup show active-toolchain
RUN cargo install --locked cargo-auditable@0.7.8

FROM toolchain AS skeleton
WORKDIR /source
COPY . .
RUN sh skeleton.sh /skeleton

FROM toolchain AS build
COPY --from=skeleton /skeleton/ ./
RUN cargo auditable build --release --locked --workspace
COPY . .
RUN find libs services -name '*.rs' -exec touch {} + \
    && cargo auditable build --release --locked --workspace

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
    CMD ["/busybox", "wget", "-q", "-O", "/dev/null", "http://127.0.0.1:9080/health"]
ENTRYPOINT ["/service"]
