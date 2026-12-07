**Updates**

* Commands the agent runs now go to a sandbox that sees only the project folder, in every mode but YOLO. The project folder stays writable, and the sandbox has no network unless you turn on Network in the sandbox in Code's settings. Even then, commands reach only the public internet, through a proxy Draggy runs.
* On Linux the sandbox is a small Debian virtual machine. It needs KVM, so /dev/kvm must be there and open to you, and `zstd` must be installed. The first time, Draggy asks before it downloads the disk (about 155 MB).
* On Windows the sandbox is a WSL container. A new install sets up WSL. Windows asks for administrator rights, and you may have to restart before the sandbox works. Updating from build 18 does not set up WSL by itself: the line above the message box then offers Set up WSL, which runs the installer's step after you agree.
* On a Mac with Apple silicon the sandbox is the same Debian virtual machine. The first time, Draggy asks before it downloads the disk and the kernel it starts (about 188 MB). Draggy supports Apple silicon only on macOS.
* Where the sandbox cannot start, a line above the message box says why, and every command asks you first, Turbo included. Background tasks do not run in the sandbox yet.
* Hooks run your own commands before and after tool calls and when a session starts or stops. They run on this computer in every mode, and a project's hooks run only after you trust them.
* The agent can hand a task to a subagent with its own context. It shows as a card you can stop. Subagents use a weak, medium or strong model, and child runs per turn have no limit by default.
* Routines run a saved prompt on a schedule you pick in a Set frequency dialog. A Telegram bot can talk to Draggy from chats you pair, with approvals as buttons.
* Compare models sends one prompt to two, three or four models and shows the answers side by side with time, tokens and cost.
* Rewind takes a chat and its files back to an earlier message, after a preview. A whole session can be exported, and any chat can be forked.
* Draggy can remember short notes about you and your projects, and you can edit them in the memory editor.
* Ctrl+K finds past chats by what was said in them, and the model can search them too. After a long Code task, a card offers to draft a skill from it.
* Settings, Extensions has an Import tab that copies skills, instructions and MCP servers from Claude Code and Codex. Keys and tokens are never copied.
* Slash commands and agent presets can live in a project's .draggy folder, and load once you trust that folder.
* With many MCP tools, the model loads the ones it needs when it needs them. Agent turns no longer stop after 75 steps.
* Long chats fold when a quarter of the model's window is left.
* Text size is set in pixels, from 7 to 16, and now sizes all text in the app. The size you picked in build 18 carries over.
* Add files takes videos, which play in the same square tile as images. Cmd or Ctrl with plus and minus zooms the window.
* Your messages show exactly as you typed them. Answers can draw Mermaid diagrams.
* The Research tab is gone from Settings. Its options are on the Web page.
* The `draggy` command line tool now comes with Draggy. The Windows installer asks whether to install it and adds it to your `Path`, updates from inside Draggy add it too, and running the installer again and unticking the box removes it, the Linux packages put it in `/usr/bin`, and on macOS and with the AppImage, Settings, General has a Command line tool row that adds it. `draggy --version` prints the build number.

**Fixes**

* The engine downloaded on first use now comes from a llama.cpp release at least three days old, and a file without a published checksum is refused.
* Chats are saved in Draggy's database again, and a database that cannot be opened is left as it is instead of being set aside. Chats that build 18 kept in the window's own storage move into it on the first launch.
* Escape on an open image or on Settings no longer stops the agent.
* A message you queue during a reply now waits for the whole reply.
* File tools can no longer change anything inside a .git folder, and pictures from the web in answers load only after a click unless they come from Wikimedia, Pexels, Pixabay or Flickr.
* On Windows, Git Bash no longer leaves its PATH and TEMP behind for the next command, and command output in your system's code page reads correctly.
