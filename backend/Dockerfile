FROM rust:1.100.1-alpine@sha256:1906bb6dd3d6de828a5b0707f06fb35c1f1de4e79c3bceb0193df54e7caa6d32 AS toolchain
RUN apk add --no-cache bash g++ make
WORKDIR /backend
COPY rust-toolchain.toml ./
RUN rustup show active-toolchain
RUN cargo install --locked cargo-auditable@0.7.8

FROM toolchain AS skeleton
WORKDIR /source
COPY . .
RUN sh skeleton.sh /skeleton

FROM toolchain AS identity-files
COPY --from=skeleton /skeleton/ ./
COPY libs/compose-identity/ libs/compose-identity/
RUN cargo auditable build --release --locked -p compose-identity
RUN mkdir -p /mounts/state /mounts/gateway /mounts/traffic-generator && for service in services/*-service; do \
      name=$(basename "$service"); mkdir -p "/mounts/$name" "/mounts/$name-jobs"; \
    done

FROM gcr.io/distroless/static-debian13:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5 AS compose-identity
COPY --from=identity-files --chown=10001:10001 /mounts/ /run/jaypay/
COPY --from=identity-files /backend/target/release/compose-identity /issuer
USER 10001:10001
ENTRYPOINT ["/issuer"]

FROM toolchain AS build
ARG CRATES
COPY --from=skeleton /skeleton/ ./
RUN cargo auditable build --release --locked ${CRATES:---workspace --exclude compose-identity}
COPY . .
RUN find libs services -name '*.rs' -exec touch {} + \
    && cargo auditable build --release --locked ${CRATES:---workspace --exclude compose-identity}

FROM build AS binary
ARG SERVICE
RUN test -n "$SERVICE" || { echo "Build with --build-arg SERVICE=<directory under backend/services>" >&2; exit 1; } \
    && test -f "services/$SERVICE/Cargo.toml" || { echo "backend/services/$SERVICE holds no crate" >&2; exit 1; } \
    && cp "target/release/$SERVICE" /service

FROM busybox:1.38.0-musl@sha256:d08c8fa1bd2ff48a2e28bab531d5076edf66eed42730a526557206210ebe529c AS busybox

FROM gcr.io/distroless/static-debian13:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5
COPY --from=busybox /bin/busybox /busybox
COPY --from=binary /service /service
LABEL jaypay.logs=stdout
USER 10001:10001
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=5s --start-period=10s --retries=6 \
    CMD ["/busybox", "wget", "-q", "-O", "/dev/null", "http://127.0.0.1:9080/health"]
ENTRYPOINT ["/service"]
