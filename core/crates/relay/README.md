# draggy-relay

The relay for Draggy's remote access. The desktop app and the phone each open a WebSocket to it, and it passes their end-to-end encrypted messages between them. It also serves a small loader page. The interface comes from the desktop app over the encrypted link.

The app uses `wss://relay.draggy.org` unless you give it another address, so you only need this to run your own.

## Build and run

With Docker, from the repository root:

```sh
docker build -f core/crates/relay/Dockerfile -t draggy-relay .
docker run -d --restart unless-stopped -p 127.0.0.1:8787:8787 draggy-relay
```

Without Docker, from `core/`:

```sh
cargo build --release -p draggy-relay
./target/release/draggy-relay --listen 127.0.0.1:8787
```

## TLS

The relay speaks plain HTTP, so put a reverse proxy in front of it to terminate TLS. Give it a host name of its own and forward the whole root path, including WebSocket upgrades. With Caddy, which gets the certificate itself:

```
relay.example.com {
    reverse_proxy 127.0.0.1:8787
}
```

The relay pings each connection every 25 seconds, so your proxy's idle timeout needs to be longer than that.

Then, in Draggy, open Settings > Remote access, choose Advanced and enter `wss://relay.example.com`.

## What it can see

It cannot read messages: the keys stay on the desktop and the phone, and the pairing code in the link's fragment is never sent to any server. It does see IP addresses, timing, message sizes and the room id in each request path, which your proxy may log.

The phone runs the loader this server sends. Whoever controls the relay could serve a changed loader, so only give people a relay they can trust.

## Deploying relay.draggy.org

Render builds it from `main` when a commit changes `core/crates/relay/`, `core/crates/remote/`, `shared/remote-client/` or `core/Cargo.toml`. A commit that only changes `core/Cargo.lock` does not trigger a deploy, so start that one by hand in Render.
