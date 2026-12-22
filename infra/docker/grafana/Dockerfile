FROM grafana/grafana:13.4.0@sha256:0dcf4655bb133fe9f477dadc16c89b28d3da234b4598221ea693c391ac0d68b2 AS plugins
ARG CLICKHOUSE_PLUGIN=grafana-clickhouse-datasource
ARG CLICKHOUSE_PLUGIN_VERSION=4.23.5
ARG CLICKHOUSE_PLUGIN_SHA256_AMD64=c1d661a92f49fb360ce08091bbdcba8f1c47fca578ceb55289028e6f57a2088b
ARG CLICKHOUSE_PLUGIN_SHA256_ARM64=7fc8c084d3d2318660671124a9b0981bf43233e0f95b7cb8e0eaecd664d9e8e7
USER root
RUN set -eu; \
    case "$(uname -m)" in \
      x86_64) arch=amd64; sha256=$CLICKHOUSE_PLUGIN_SHA256_AMD64 ;; \
      aarch64) arch=arm64; sha256=$CLICKHOUSE_PLUGIN_SHA256_ARM64 ;; \
      *) echo "no checksum of $CLICKHOUSE_PLUGIN $CLICKHOUSE_PLUGIN_VERSION is pinned for $(uname -m)" >&2; exit 1 ;; \
    esac; \
    wget -q -O /tmp/plugin.zip "https://grafana.com/api/plugins/$CLICKHOUSE_PLUGIN/versions/$CLICKHOUSE_PLUGIN_VERSION/download?os=linux&arch=$arch"; \
    echo "$sha256  /tmp/plugin.zip" | sha256sum -c -; \
    mkdir /plugins; \
    unzip -q /tmp/plugin.zip -d /plugins; \
    grep -q "\"version\": \"$CLICKHOUSE_PLUGIN_VERSION\"" "/plugins/$CLICKHOUSE_PLUGIN/plugin.json"; \
    test -x "/plugins/$CLICKHOUSE_PLUGIN/gpx_clickhouse_linux_$arch"

FROM grafana/grafana:13.4.0-slim@sha256:d9396b0512fbc30b7512e230982ca9be6462c4db0da3fa541da7f8b346ac82e2
USER root
RUN apk upgrade --no-cache
USER 472
COPY --from=plugins /usr/share/grafana/data/plugins-bundled/prometheus /usr/share/grafana/data/plugins-bundled/prometheus
COPY --from=plugins /usr/share/grafana/data/plugins-bundled/canvas /usr/share/grafana/data/plugins-bundled/canvas
COPY --from=plugins /plugins /usr/share/grafana/plugins
ENV GF_PATHS_PLUGINS=/usr/share/grafana/plugins \
    GF_PLUGINS_PREINSTALL_DISABLED=true \
    GF_PLUGINS_PUBLIC_KEY_RETRIEVAL_DISABLED=true \
    GF_PLUGINS_PLUGIN_ADMIN_ENABLED=false \
    GF_ANALYTICS_REPORTING_ENABLED=false \
    GF_ANALYTICS_CHECK_FOR_UPDATES=false \
    GF_ANALYTICS_CHECK_FOR_PLUGIN_UPDATES=false
HEALTHCHECK --interval=5s --timeout=5s --start-period=20s --retries=12 CMD ["wget", "-q", "-O", "/dev/null", "http://127.0.0.1:3000/api/health"]
