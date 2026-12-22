# Build from the repository root: the relay serves the React phone client.
#   docker build -f core/crates/relay/Dockerfile -t draggy-relay .
FROM node:24-bookworm-slim AS web
WORKDIR /src
COPY app/package.json app/package-lock.json app/.nvmrc ./app/
COPY app/tsconfig.json app/tsconfig.app.json app/tsconfig.node.json app/tsconfig.remote.json ./app/
COPY app/vite.remote.config.ts app/remote.html app/postcss.config.js ./app/
COPY app/src ./app/src
COPY app/public ./app/public
COPY shared/remote-client ./shared/remote-client
COPY shared/errors ./shared/errors
COPY shared/strings ./shared/strings
RUN cd app && npm ci --ignore-scripts --no-audit --no-fund && npm run build:remote

FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY core core
COPY shared/remote-client shared/remote-client
RUN cargo build --release --locked --manifest-path core/Cargo.toml -p draggy-relay

FROM debian:bookworm-slim
COPY --from=build /src/core/target/release/draggy-relay /usr/local/bin/draggy-relay
COPY --from=web /src/app/dist-remote /app/dist-remote
ENV DRAGGY_REMOTE_DIST=/app/dist-remote
USER 65534:65534
EXPOSE 8787
# The relay shuts down cleanly on Ctrl+C, which is SIGINT.
STOPSIGNAL SIGINT
ENTRYPOINT ["draggy-relay"]
CMD ["--listen", "0.0.0.0:8787"]
