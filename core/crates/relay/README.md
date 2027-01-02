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

The relay pings each connection every 25 seconds, so your proxy's idle timeout needs to be longer than that. A computer that has not answered for 75 seconds loses its room.

Then, in Draggy, open Settings > Remote access, choose Advanced and enter `wss://relay.example.com`.

## Limits

The relay holds 10,000 rooms, one for each computer that is connected. One network address may hold 100 of them, and an IPv6 /64 counts as one address.

Behind a proxy, every computer seems to come from the proxy's address. Start the relay with `--proxies 1` so it reads the real address from the `X-Forwarded-For` header your proxy adds, or with a higher number if several proxies are chained and each one adds to that header. Only set it when the relay can't be reached without going through the proxy, because anyone who calls it directly can write that header themselves. With Docker, add `--listen 0.0.0.0:8787 --proxies 1` after the image name. If you don't know the number, start the relay without it and connect one computer: the log says how many addresses it came with.

Without `--proxies` the header is ignored, and the limit per address is not applied to local and private addresses, since those are usually a proxy.

## What it can see

It cannot read messages: the keys stay on the desktop and the phone, and the pairing code in the link's fragment is never sent to any server. It does see IP addresses, timing, message sizes and the room id in each request path, which your proxy may log.

The phone runs the loader this server sends. Whoever controls the relay could serve a changed loader, so only give people a relay they can trust.

## Deploying relay.draggy.org

Render builds it from `main` when a commit changes `core/crates/relay/`, `core/crates/remote/`, `shared/remote-client/` or `core/Cargo.toml`. A commit that only changes `core/Cargo.lock` does not trigger a deploy, so start that one by hand in Render.
