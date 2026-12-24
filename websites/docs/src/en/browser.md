---
title: "Browser"
description: "Search the web, read pages and drive a real browser window."
section: use
---

## Web and the browser

`search_web` runs a query; `read_url` fetches a page and extracts its text. Both accept `http` and `https` on the public internet only, so they cannot be pointed at a local file. The browser tool refuses private addresses too, including public names that point at your local network. <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd> opens the pane.

The browser pane opens on Windows, macOS and Linux, so you can browse beside a chat on all three. It uses WebView2 on Windows, WKWebView on macOS and WebKitGTK on Linux. Its ad blocker uses filter lists from uBlock Origin, EasyList and AdGuard, and you can switch blocking off in the pane. On Windows the adblock-rust engine checks each request. On macOS and Linux the lists become WebKit content rules, which cover fewer kinds of filter and can take a while to prepare the first time.

The pane has tabs. **New tab** opens one, and **Open in system browser** sends the page to your usual browser.

For sites that need clicking through, the agent drives a browser with its interactive tools, and the pane shows each page it visits in its own **Agent** tab. A bar on that tab says what the agent is doing, with **Pause**, **Resume**, **Stop** and **Take over**. When a page needs a sign-in, a verification or a sensitive field, the tab is marked **Needs you** and the agent waits for you.

On Windows the agent drives the pane itself. On macOS and Linux it drives Chrome for Testing, a copy of Chrome kept apart from your own Chrome, its cookies and its history. Draggy offers it during setup, in an **Agent setup** tab in the pane, and under **Agent browser** in `Settings → Chat → Preferences`, and downloads nothing until you agree. The download is checked against a SHA-256 pinned in Draggy. The browser starts at the agent's first browser step and quits when you close the Browser pane, about five minutes after its last step, or when you remove it in Settings. Draggy never runs Chrome without its sandbox, so where that sandbox cannot start, inside a container for example, the agent browser is not offered and the agent reads pages with `search_web` and `read_url` instead.

![An ad blocker test page open in Draggy's own browser window, with its protection score shown.](shot:app-browser)

A page behind a Cloudflare or captcha check is reported as needing a person. Pass it yourself in the browser, and the model can read the site afterwards, because you share one session.
