---
title: "Browser"
description: "Search the web, read pages and drive a real browser window."
section: use
---

## Web and the browser

`search_web` runs a query; `read_url` fetches a page and extracts its text. Both accept `http` and `https` on the public internet only, so they cannot be pointed at a local file. The browser tool refuses private addresses too, including public names that point at your local network. <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd> opens the pane.

The browser pane opens on Windows, macOS and Linux, so you can browse beside a chat on all three. It uses WebView2 on Windows, WKWebView on macOS and WebKitGTK on Linux. On Windows, its ad blocker runs filter lists from uBlock Origin, EasyList and AdGuard on the adblock-rust engine, and you can switch blocking off in the pane.

For sites that need clicking through, the agent drives the pane with its interactive browser tools, and the pane opens to show each page it visits. For now these tools run on Windows only. On macOS and Linux the agent uses `search_web` and `read_url`, which work on all three systems.

![An ad blocker test page open in Draggy's own browser window, with its protection score shown.](shot:app-browser)

A page behind a Cloudflare or captcha check is reported as needing a person. Pass it yourself in the browser, and the model can read the site afterwards, because you share one session.
