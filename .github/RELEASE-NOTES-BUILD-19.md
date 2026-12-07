**Updates**

* Agent commands run in a sandbox except in YOLO.
* The sandbox has no network unless you turn it on.
* The Linux sandbox needs KVM and `zstd` installed.
* On Windows the installer sets up the WSL sandbox.
* On Apple silicon Macs the sandbox is a Debian VM.
* If the sandbox cannot start, every command asks first.
* Hooks run your own commands around tool calls and sessions.
* The agent can hand tasks to subagents you can stop.
* Routines run a saved prompt on a schedule you pick.
* A Telegram bot can chat with Draggy and handle approvals.
* Compare models shows up to four answers side by side.
* Rewind returns a chat and its files to earlier messages.
* Sessions can be exported and any chat can be forked.
* Draggy can remember short notes about you and your projects.
* Ctrl+K searches past chats by what was said in them.
* After long Code tasks, Draggy offers to draft a skill.
* Import skills and MCP servers from Claude Code and Codex.
* Projects can hold slash commands and agent presets in `.draggy`.
* The model loads MCP tools only when it needs them.
* Agent turns no longer stop after 75 steps.
* Long chats fold when a quarter of the window remains.
* Text size now goes from 7 to 16 pixels everywhere.
* Add files now takes videos.
* Cmd or Ctrl with plus and minus zooms the window.
* Your messages show exactly as you typed them.
* Answers can draw Mermaid diagrams.
* Research settings moved from their own tab to Web.
* The `draggy` command line tool now ships with Draggy.

**Fixes**

* The engine download now refuses files without a published checksum.
* Chats are saved in Draggy's database again.
* Build 18 chats move into the database on first launch.
* Escape on images or Settings no longer stops the agent.
* A queued message now waits for the whole reply.
* File tools can no longer change anything inside `.git` folders.
* Web pictures in answers load only after a click.
* On Windows, Git Bash no longer leaks PATH and TEMP.
* Windows command output in your code page now reads correctly.
* Queued messages wait for their own project to be shown.
* Claude thinking models no longer fail on later messages.
* Approval cards update as soon as the sandbox is ready.
* Stop during sandbox startup ends the command before it runs.
* Editing a file that is not UTF-8 is refused.
* Stop now also halts the local engine's work.
* Local servers no longer hold their port after a crash.
* Resumed model downloads restart when the server file changed.
* Engine release lists no longer time out on slow connections.
* Pages can no longer send the agent to local addresses.
* MCP tools get proper lists and objects as arguments.
* MCP tools with long names now work.
* The project memory editor saves every changed tab.
* Cancelling Talk turns the microphone off at once.
* Long spoken replies are no longer cut off.
* Deleting a chat stops its background tasks and queued messages.
* Install and restart saves your chats first.
* Run as administrator on Windows reads output in any language.
* A Windows startup failure shows an error instead of closing.
* Full screen Mac windows no longer leave room for buttons.
* The blocked microphone message names the right settings everywhere.
