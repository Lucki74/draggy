# Build from the repository root: the relay embeds the web client in shared/remote-client.
#   docker build -f core/crates/relay/Dockerfile -t draggy-relay .
FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY core core
COPY shared/remote-client shared/remote-client
RUN cargo build --release --locked --manifest-path core/Cargo.toml -p draggy-relay

FROM debian:bookworm-slim
COPY --from=build /src/core/target/release/draggy-relay /usr/local/bin/draggy-relay
USER 65534:65534
EXPOSE 8787
# The relay shuts down cleanly on Ctrl-C, which is SIGINT.
STOPSIGNAL SIGINT
ENTRYPOINT ["draggy-relay"]
CMD ["--listen", "0.0.0.0:8787"]
