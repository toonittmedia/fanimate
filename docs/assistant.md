# The Assistant

*Added in 0.5.0. Running your own agent in the panel needs 0.7.0 or later.*

The Assistant is a panel beside the canvas where you ask for an edit or an animation in plain words ("fade the title in over 12 frames"). An agent you already have (Claude Code, Codex, Antigravity, OpenCode or Grok) or a model reached with a key turns the request into calls of the [scripting API](scripting.md), and Fanimate runs them on the project you have open. It is optional, off until you set it up, and one switch hides every AI feature.

## What it does and does not do

- **It works through the API, not around it.** Every call is a transaction, so it is one undo step, all or nothing, and it is refused while the animation plays (the Assistant pauses playback for you before it edits). The tools it can call are the call table of the API, generated from `fanimate_api::rpc::METHODS`: a call added to the API is available to it without more work.
- **It can see its work.** The `render_frame` tool gives it a picture of a frame, or a numbered sheet of up to 12 frames, so it can check a drawing or a movement before it says it is done. It can also lay several frames over each other, draw the paths that hands and feet take, and check a walk for slipping feet, knees bending backwards and a loop that does not close.
- **It cannot save, close or quit.** It gets the `read` and `edit` permissions a script can be given, never `save`. You save when you are happy.
- **Everything it creates is labelled.** Each layer it makes carries a record saying a tool made it (`assistant`, with the model's name, Fanimate's version and the date), inside the same undo step as the layer. A studio can tell what was generated. Layers you drew carry nothing.
- **You see what it is doing.** A line over the message box says what it is doing and for how long. What it thinks, looks at (with a small picture) and runs outside Fanimate appears as it happens, then folds under "Worked for 34s"; click that line to open it again.
- **You see what it changed.** The changes of one message are one card in plain words, with a frame that changed, before and after. **Keep** closes the card, **Undo** takes back everything in it as one step (while nothing else has been done since), and **Show** selects the layers and goes to the frame.

## Starting

Open it with **Ctrl+K** (Assistant in the Edit menu), the **Assistant** button at the right of the title bar, or Window > Assistant. The first time, the panel shows **Get started**. Fanimate looks for Claude Code, Codex, Antigravity, OpenCode and Grok on the computer and offers the ones it finds: choose one and press **Allow**. There is no key and no command to run. See [Running your own agent](#running-your-own-agent-in-the-panel).

Without an agent (or if you prefer), choose **A key or a local model**:

1. **Provider.** Anthropic (Claude), OpenRouter (one key reaches many models), or any service or local server that speaks the OpenAI chat API (OpenAI, Ollama, LM Studio, a studio's own gateway).
2. **Model.** The name the provider uses; a few are offered by name, and **Another model** takes the id of any other.
3. **Key.** Paste it and choose Save. Keys are kept in `ai-keys.json` in Fanimate's data folder, readable by your account only (mode 0600 where the system has modes), never in a project, in the settings saved with the layout, in a log or on a command line. An environment variable (`ANTHROPIC_API_KEY`, `OPENROUTER_API_KEY` or `OPENAI_API_KEY`) always wins and nothing is saved then. An address on this computer (such as Ollama's) needs no key. Using the operating system's credential store instead is planned.
4. **Allow sending.** Fanimate asks once for each destination before the first message is sent there, and says what a message contains.

## Running your own agent in the panel

Fanimate starts the agent program you installed, signed in as you already are, and gives it Fanimate's tools. It never shows a sign-in of its own and never reads or stores the agent's credentials. What the agent does counts towards your account with its maker.

| Agent | Needs | Your messages go to |
|---|---|---|
| [Claude Code](https://code.claude.com/docs/en/setup) | A paid Claude plan or API credit | Anthropic |
| [Codex](https://developers.openai.com/codex/cli) | A ChatGPT or OpenAI account | OpenAI |
| [Antigravity](https://antigravity.google) (`agy`) | A Google account | Google |
| [OpenCode](https://opencode.ai/docs) | An account with a model service, set up in OpenCode | The service you chose in OpenCode |
| [Grok](https://grok.com/product/build) | A Grok account | SpaceXSI |

If none is installed the panel says so and links to each one's install page. Install one, sign in to it once in a terminal, and choose **Look again** in the panel's settings. Everything else in Fanimate works without any of them.

The menu under the message box chooses the agent and its model, and names the model that will answer. Fanimate asks each agent you allowed for its models once a run, by starting it and ending it again without sending anything you wrote (some agents keep an empty conversation in their own history). "Default model" shows only when the list could not be read. The menu beside it, with the padlock, chooses what happens when the agent wants to do something **outside Fanimate**, such as running a command or writing a file (changes to your project never ask, because you can undo them):

- **Ask** (the default) shows a card with the command or the file and three answers: Allow once, Always allow (for this chat) and No. Claude Code asks every time, even for commands its own settings allow. Codex and Antigravity still run what their own settings trust. OpenCode and Grok can be set to run everything without asking; Fanimate starts them so that they ask, for its own runs only, and leaves your settings as they are.
- **Auto** never asks. What the agent's own safety check does not allow is refused. OpenCode, and an Antigravity account that has no such check, get a fixed rule from Fanimate: it may look at files and write ordinary files in the project's folder, and commands, deleting, moving, web pages, `.fnm` projects and hidden files are refused.

The agent works in the folder your project is saved in. A project that is not saved, or that sits directly in your home folder, Desktop, Documents or Downloads, gets an empty folder in Fanimate's data folder instead. Settings that a project folder brings for Claude Code or OpenCode are not read. Antigravity's own rules let it write to the system's temporary folder without asking.

**Attachments.** Paste, drop or choose with the paper clip, up to 8 a message:

- **A layered picture** (PSD or OpenRaster). The agent sees one flat picture of it and the names of its layers. Asked to put it in the scene, it adds a group with a separate image layer for each, ready to rig.
- **A picture** (PNG or JPEG). The agent looks at a smaller copy. Ask it to put the picture in the scene and it places the file you attached, at full size, as one undo step (`place_picture`). It is not labelled as AI-made, because the artwork is yours.
- **A Fanimate project** (`.fnm`). The agent gets its size, length, layers, bones and saved styles, with a sheet of eight frames, and can look at more of it. It is a reference: neither that file nor your open project is changed by looking.
- **A video** (`.mp4`, `.mov`, `.m4v`, `.webm`, `.mkv`, `.avi`, `.flv`). The agent gets a sheet of 12 numbered frames with their times, and can ask for a closer sheet of any stretch of it. Ask it to put the video in the scene and it adds a video layer on the current frame, as one undo step (`place_video`). This needs your own FFmpeg, as video layers do.

Pictures and sheets are kept in Fanimate's data folder for a day, because some agents read them from there. Attachments belong to the conversation: an earlier chat opened again no longer has them.

**Your asset folders.** In the Assistant's settings, **Add folder** lets it look through a folder of yours: list it, search names, see PNG, JPEG, SVG and `.fnm` files, and place a picture or drawing when you ask. It only reads. It cannot reach anything outside the folders you added, it does not follow links or junctions out of them, and it does not see hidden files or other kinds of file.

**Artwork from the web.** Ask it to find a picture and it searches [Openverse](https://openverse.org) for public domain and CC0 pictures only. The first time, you press **Allow searching**; your search words are all that is sent. Each result shows its licence, creator and source page, and nothing is downloaded into your project until you press **Add to project** on it. The layer keeps the title, creator, licence and source address. Openverse does not verify licences and allows only a few searches a day without an account, so check the source page before you publish. Fanimate is not endorsed or certified by Openverse. Work offline and the computer's policy stop the search.

**Names.** Type `@` and part of the name of a layer, a bone or a saved style, and choose it from the list. The agent is told exactly which one you mean, even when two have the same name.

**Copying.** Text in the chat can be selected and copied with Ctrl+C, and right-clicking a message copies all of it. While text is selected, the clipboard keys leave layers and the canvas alone.

**Preview.** Click any picture (one you added, one the agent looked at, or a before and after) to see it large. Esc, the close button or a click outside closes it, and the arrow keys step through the pictures of the same message.

**Width.** On a small window the Assistant takes the place of the right column and its width, and hands the width back when it closes.

**Settings and earlier chats.** The two buttons at the top open one or the other in place of the chat; the arrow beside the title, or the same button, goes back.

**Earlier chats.** The chats button at the top lists the last 50, this project's first. Open one to read it or carry on; the agent goes back to its own conversation when it still has it, and is otherwise told what was said. They are kept in `assistant/chats` in Fanimate's data folder, as words only (no pictures), and nowhere else. The bin beside a chat deletes it; the agent's own record of the conversation is the agent's.

You can write the next message while it works; it is sent when the current one is done. **Stop** ends the message being worked on, and anything the agent still tries to change after that is refused.

## Several chats at once

A chat belongs to the project it was started on and keeps working when you switch tabs or minimise Fanimate. The Assistant button and the tabs show which are working, waiting for you or done, and the chat list names them under "Running now".

Chats on one project edit the same document, so they keep out of each other's way:

- A chat that changes a layer (or the camera) holds it until its task ends. Another chat that tries to change it is told who has it and works on something else. The Layers panel marks a held layer.
- You are never locked out. When you change a held layer, the chat holding it is told, and reads it again before it changes it.
- Each chat can leave a short note saying what it is doing. The others read it, and so do you, in "Running now".
- While another chat holds something, an agent can undo only its own last step.

Fanimate does not split a job between agents: you start each chat and say what it does.

**Notifications.** When Fanimate is not in front and a chat finishes or needs an answer, the taskbar button flashes and the system shows a notification with the project's name. Turn them off in your system's notification settings.

**Closing.** Closing a tab or quitting while a chat is working asks first.

## What a message sends

Your words, the attachments you add and what the model asks to see of them or of your asset folders, the project's name, size, frame rate and frame range, the playhead frame, the names and ids of the selected layers and of those named with `@`, and whatever the model then asks to look at through the read tools (the layer list, a layer's keys and so on). The line under the message box ("Context: Title, frame 12") says what a message is about. Nothing is sent until you press Send, and no project file is uploaded. Artwork search, when you allow it, sends the search words to Openverse and downloads the pictures you pick. Fanimate itself sends nothing else and has no telemetry. What a provider does with what it receives is governed by that provider's own terms.

## Working offline, and turning it off

- **Work offline** (Edit > Preferences) stops the Assistant reaching any service that is not on this computer. A local model still works.
- **Turn off all AI features** (in the panel's settings) hides the panel, Ctrl+K, the Assistant button and the link for other programs.
- **Policy files** (`fanimate-policy.json` beside the program, `policy.json` in the user folder; see [install.md](install.md)) can set `ai` to false or `offline` to true for a whole computer. The Assistant starts only if the policy allows it.

## Driving Fanimate from an agent's own window

The other way round also works: an agent open in your terminal can work on the project, through the Model Context Protocol. Turn on **Let other programs control Fanimate** in the Assistant's settings, then run one command once in a terminal (the panel has a Copy button for each, with the path to `fanimate-cli` filled in):

```
claude mcp add --scope user fanimate -- fanimate-cli mcp --app
codex mcp add fanimate -- fanimate-cli mcp --app
agy mcp add fanimate fanimate-cli mcp --app
```

The agent then lists Fanimate's tools and works on the project open in the window: you watch it happen, and Ctrl+Z works. It has the same limits as the Assistant (it can change the project but not save or close it, and what it creates is labelled `external-agent`). It is not offered the tools about the panel's own conversation: attachments, your asset folders and artwork search.

`fanimate-cli mcp project.fnm` serves the same tools on a project file with no window, saving after each change, for an agent running on a server. `--permissions read` lets it look and not touch.

The link is a socket on `127.0.0.1` only, protected by a random token written to `host.json` in Fanimate's data folder (the folder `FANIMATE_HOST_FILE` can override). It exists only while the switch is on.

## For developers

- `crates/fanimate-agent` holds everything that is not the window: the tools (a JSON Schema worked out from each method's parameter list), the MCP server, the Anthropic and OpenAI-style adapters (requests are sent by the system's `curl`, with the key on its standard input), the agent loop and the plain-words descriptions of changes. It has no UI code.
- `crates/fanimate-app/src/assistant/` runs requests on the UI thread: the model's thread and the socket's clients send each request line to the frame loop, which runs it through `fanimate_api::rpc` on the live editor. Nothing edits a project from another thread.
- `crates/fanimate-agent/src/cli/` runs installed agents. Each protocol (`claude`, `codex`, `acp`) is a `Talk`: a line of JSON in, lines to send and events out, with no input or output of its own, so it is tested with recorded lines. `session` owns the process, `find` finds the programs. `cargo run -p fanimate-agent --example agent` tries one by hand on your own account. The way agents are run and their permission modes are mapped follows [Orca](https://github.com/stablyai/orca) (MIT); no code was copied.
- `crates/fanimate-app/src/assistant/agents.rs` keeps the agent for the open chat. It reaches the project over a private link of its own (`Host::private`), so "Let other programs control Fanimate" can stay off.
- `Api::with_provenance` is what labels created layers; use it for any tool that is a model.
