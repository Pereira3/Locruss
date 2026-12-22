# Roadmap

What is still to do, **most important first**. Finished work, and the decisions behind it, is in
[docs/HISTORY.md](docs/HISTORY.md).

## Priorities

| # | What | Status |
|---|---|---|
| 1 | Known limits of what exists: attachments, images, web search | Open |
| 2 | Security: residual risks | Documented |
| 3 | **Coding coworker**: agent mode for a project folder (phase 5) | Steps 1 to 3 built (2 and 3 not yet released) |
| 4 | Other platforms: **Linux first**, then macOS and phones (Android first) | Linux: a first version runs, with its sandbox, memory limits and self-update (see section 4) |
| 5 | MCP tools: local files, other apps (phase 4b) | Lowest priority |

---

## 1. Known limits of what exists

### Attachments
- Word, Excel and PowerPoint files from before 2007 (.doc, .xls, .ppt): the text is read (of a .doc also its
  headers and footers, notes, comments and text boxes). Files protected with a password are refused.
- Pictures inside a document (.docx, .xlsx, .pptx, OpenDocument) are added as images with a button on the
  attached file. Not added: charts (they are drawn by the program, not stored as pictures), drawings in EMF,
  WMF or SVG, pictures smaller than 120 pixels, and pictures in the old formats above. In OpenDocument files,
  speaker notes, comments and text kept by tracked changes are read along with the rest.
- Scanned PDFs: the pages are drawn the way a viewer draws them and sent as pictures, any pages, ten at a
  time. Their text is read by a model that can see images.
- Word files: pages can be chosen when the file says where its pages end (a page break, or the marks Word
  leaves when it saves). A file written by another program may have none and is then read whole.

### Creating images
- Editing takes the picture to change and up to two more pictures to take things from, and a painted area
  limits the change to one part. The area is painted on a small preview (128 cells on the long side), so its
  edge is soft: fine for "this object", not for exact outlines.

### Web search
- DuckDuckGo's no-key page has unpublished limits (many searches in a few minutes trigger a temporary block).
  Locruss spaces its searches and leaves DuckDuckGo alone for five minutes after a block; Brave Search and
  SearXNG are the alternatives in Settings.
- The text of pages read for an earlier answer is not sent again in later messages (it would fill the
  context). The model is told which pages they were and may open them again.

## 2. Security: residual risks
Documented, with no simple fix:
- Engine downloads trust llama.cpp's and stable-diffusion.cpp's GitHub releases (the fingerprint comes from the
  same place).
- A malicious model file is the strongest remaining route for models the user adds. Both engines run in a
  sandbox with no network where the graphics driver works in it (Windows and Linux); otherwise the user is
  asked once, with what it means, before they run without it, and Setup says which.
- `latest.json` itself is unsigned (someone with repo write access could point "latest" at an older signed
  release: delete releases with known vulnerabilities).
- Windows/WebView2 crash dumps follow Windows' diagnostic settings.
- Web pages can detect that an engine is running on localhost (but can't use it).
- The record of an engine's files, checked before each start, is kept in the engine's own folder (anything
  able to change the engine's files could rewrite it wherever it is kept).
- A web page or a file can hold the words a chat model uses to mark turns; Locruss breaks the known forms in
  everything it fences as untrusted. A model whose marks are none of the known forms is not covered.
- The image engine's memory limit on Windows counts only its own private memory (not mapped files or shared
  GPU memory); the check before each image is the main protection.

**Standing task:** re-check the engines' options whenever their version is updated (last done 2026-12-22 for
llama.cpp b13604: what is new there is off unless asked for, and Locruss asks for none of it).

## 3. Coding coworker (agent mode for a project folder)
- **Goal:** Locruss helps develop code in a folder the user chooses as the project's repository.
- **Step 1, built (released in 0.2.0): reading a project.** In a coding chat (`</> Code`), *Add project folder*
  links one folder to the chat; the AI can list, read and search its files, and nothing else. Details in
  [docs/HISTORY.md](docs/HISTORY.md).
- **Step 2, built (not yet released): changes the user approves.** The AI proposes a change to a file or a new
  file; the chat shows it as a card with **Apply** and **Reject**, and nothing is written before Apply. Every
  applied change has **Undo** (and **Undo all** per answer). Automatic approval is a switch per chat, off by
  default. Details in [docs/HISTORY.md](docs/HISTORY.md).
- The AI can also **delete** a file and **move or rename** one; both are always shown first, whatever the
  approval setting, and both can be undone.
- **Known limits of step 2:**
  - Undo is refused when the file was changed again after the change (by you, another program or a later
    change): undo the later change first, or use your editor or Git.
  - A change replaces one piece of text that must be found exactly once in the file; a local model sometimes
    gets that text wrong, and the change is then not made (the chat says so).
  - Text files in UTF-8, UTF-16 (with its mark) and Windows-1252 are changed and written back as they were.
    Other encodings (Shift-JIS, GBK, …) are read as Windows-1252 and would be damaged by a change: Locruss
    cannot tell them apart, so check the card before applying a change to such a file.
  - With automatic approval, these are still shown first: deleting and moving, names that start with a dot,
    and the files that tools run (`package.json`, `Makefile`, `build.rs`, `Cargo.toml`, scripts, project files
    of build tools; the list is in `changes.rs`). A tool can still be made to run a file that is not on the
    list, so automatic approval stays for projects the user trusts (the switch says so).
  - Folders are moved or deleted one file at a time (there is no change that takes a whole folder).
  - A change the model wrote as text instead of making it as a request (small models do) is always shown
    first, also with automatic approval.
- **Step 3, built (not yet released): commands the user approves.** The AI proposes one command (tests, a build,
  `git status`); the chat shows the exact program and arguments with **Run**, **Run with internet access** and
  **Don't run**. Asked every time: automatic approval of file changes never covers commands. Details in
  [docs/HISTORY.md](docs/HISTORY.md).
- **Known limits of step 3:**
  - A command runs as the user, with the user's rights (developer tools need the user's own folders and
    settings): the protection is that the user reads and approves each one. It runs under a time limit and a
    memory limit, and ends with Stop and with Locruss.
  - **"Offline" is a request, not a block.** *Run* points proxy settings nowhere and tells pip, npm, cargo, Git
    and others to work offline; a program that ignores those settings can still reach the internet.
  - One program with its arguments per command: no pipes, redirection or chaining, and no shells.
  - A command can't be answered (it gets no input): one that asks a question ends with that question unanswered.
    It is ended after a time limit the user chooses (5 minutes, up to 60: Settings).
  - **A downloaded project can make a tool start other programs.** Git settings inside the project's `.git`
    (shortcuts, an outside diff program, hooks), scripts in `package.json`, a `Makefile` or `build.rs` all run
    when the matching command is approved. Only run commands in projects you trust.
  - The model sometimes proposes commands nobody asked for. Each one still needs a click.
- A project chat has no web search, and a project folder needs a coding model. File contents and names are
  untrusted text for the model (fenced like web pages and attachments).
- **Known limits of step 1:**
  - Answers must be checked against the code. In a trial of six questions (2026-12-15, Qwen3-Coder 30B-A3B,
    16K context) the model looked before answering every time and invented nothing, but one answer had a wrong
    detail and two were incomplete because the room for files ran out.
  - The room for files depends on the context size: with 16K, about two or three file parts at a time. When
    it runs out, Locruss takes what the answer read first out of view to make room (the model is told, and can
    read it again), so a long task no longer stops there; it does get slower, since things are read twice.
  - Small coding models (7B) often write a tool request as text instead of making it. Locruss reads the usual
    ways of writing one, but such a model still loses its way in tasks of several steps: the coding models
    recommended in Setup are the larger ones.
- **Honest caveat about quality:** local models are much weaker than frontier cloud models at multi-step
  coding. Expect focused tasks to work (find where something is, explain this code, fix this error, write a
  function or a test) and large changes across many files to struggle. The UI keeps the user in control of
  every change.

## 4. Other platforms — Linux next
Locruss is released for Windows only; a first Linux version runs (below). Tauri (the app framework) supports
Linux, macOS, Android and iOS, so the interface and most of the Rust code carry over; the work is in the
Windows-specific parts:

| Windows part | What it does | On other systems |
|---|---|---|
| Job objects | Ends the engines with Locruss; memory limits for the image engine, commands and the file reader | Linux: done (process groups, the system's program groups, `prlimit`); macOS: process groups + resource limits |
| AppContainer sandbox (`sandbox.rs`) | Runs the engines and the file reader with no network and no access to the user's files | Linux: done with bubblewrap (`linux.rs`); macOS: App Sandbox |
| DXGI (`hardware.rs`) | Detects GPUs and their memory | Linux: sysfs and `nvidia-smi`; macOS: Metal |
| ACLs (`paths.rs`) | Locks a data folder outside the profile to the user | `chmod 700` and ownership checks |
| NSIS installer + updater | Installs and updates | Linux: an AppImage that updates itself, and a .deb; macOS: .dmg |

### Linux — a first version runs (2026-12-22)
Built and tried in **Ubuntu 24.04 under WSL** on the development PC, as an ordinary user.

- **What works there:** the app builds and starts; the first-run screen and the data folder (private to the user,
  `~/.local/share/LocrussData`); hardware shown; the chat engine (llama.cpp, CPU and Vulkan builds) and the image
  engine (stable-diffusion.cpp, CPU and Vulkan builds) offered from their Linux downloads, verified and unpacked;
  model downloads; starting the engine and chatting; attachments; commands in a coding chat (ended with
  everything they started, on Stop, at the time limit and when Locruss closes).
- **Sandbox** (made with bubblewrap, the program desktop Linux uses for its own app sandboxes): the file
  reader and both engines run with no network, none of the user's files, a read-only system and a reduced
  environment, as on Windows. The chat engine listens on a socket file inside its sandbox, and Locruss passes
  connections on from a port of its own. It needs the `bubblewrap` package and a system that lets ordinary
  programs make such a sandbox (Ubuntu on a PC of its own restricts this by default and may need a setting).
  Locruss tries it once: where the engine can't run in it, or would lose its graphics card in it, the user is
  asked before it runs without one; where the file reader can't, PDF, Office and image files are refused with
  the reason (text files still work).
- **Memory limits:** the file reader has one of its own; commands and the image engine run in a program group
  with a ceiling (`systemd-run --user --scope`) where the system applies one for ordinary users, which Locruss
  finds out once. Elsewhere they run without a ceiling (the time limit, Stop and the check before each image
  still apply).
- **Self-update:** the AppImage updates itself from Settings, like the Windows app (downloaded, its signature
  checked, the file replaced, restarted). Tried end to end on the development PC with a test key and a local
  update server; the release workflow builds and signs the AppImage after the Windows installer. A copy
  installed from the .deb is updated by installing the new package.
- **Known limits of this first version:**
  - Dictation is not there (whisper.cpp publishes no Linux program).
  - No NVIDIA (CUDA), AMD (ROCm) or Intel (SYCL, OpenVINO) engine builds: an NVIDIA or AMD card is used through
    the Vulkan build.
  - A graphics card's memory is only known for AMD cards (from the driver) and NVIDIA cards (from `nvidia-smi`);
    otherwise models are sized by the PC's memory.
  - A program that a command starts and that leaves the command's group on purpose is not ended with it; if
    Locruss crashes (not: closes), the command is ended but not what it had started.
  - The engines are built for Ubuntu (chat: 22.04 or later; images: 24.04 or later). On a system with older
    libraries the engine's test at install fails with the reason.

### macOS
- Apple Silicon Macs are well suited: their unified memory works like a large built-in GPU (Metal), so 8B–30B
  models run well on 16–64 GB Macs. llama.cpp publishes macOS (Metal) builds.
- Distribution on macOS has Apple's own requirements (Gatekeeper); to be looked at when this work starts.
- Downloaded engine programs must be signed or have the quarantine flag handled; building the engines into the app
  (as on phones) may be simpler.

### Phones (Android first, then iPhone) — researched 2026-12-06
- **Wanted:** the maintainer wants to run Locruss on an Android phone.
- **Text (chat):** phones run small models well: **1–4B** parameters at 4-bit (e.g. Qwen3 1.7B/4B, Gemma 3 4B),
  roughly 10–25 tokens/second on a recent high-end phone (Snapdragon 8 Gen 3 / Elite, Apple A17 Pro / A18), slower
  on mid-range. **7–8B** models fit only on phones with 12–16 GB of RAM, and are slow; the PC models (Qwen3 30B,
  gpt-oss 20B) are out of reach. Memory is tighter (the system closes apps that use too much), so stricter
  memory checks (roughly half the free RAM at most) and shorter context (4K–8K). Long answers heat the phone and
  drain the battery; it slows down after a few minutes. Reading images works with small vision models, slowly.
- **Creating images:** only small models (**Stable Diffusion 1.5-class at 512×512**): seconds using the phone's AI
  chip through vendor tools (Qualcomm AI Hub, Apple Core ML), minutes with stable-diffusion.cpp. Z-Image Turbo
  (7–12 GB while working) does not fit. A later, optional step.
- **What would change:**
  - **Engines can't be downloaded and run as separate programs**: iPhone forbids it, and Android blocks running
    programs downloaded into the app's folder. llama.cpp (later stable-diffusion.cpp) would be built **into the
    app** as a library; updating the engine means updating the app.
  - The Windows safety parts are replaced by the phone's own app sandbox; files are still only read when the user
    picks them (system file picker).
  - A phone-specific model catalog and recommendation (by RAM and chip), and a phone layout for the UI.
  - Downloads of several GB on mobile data: ask first, prefer Wi-Fi.
  - iPhone apps can only be distributed through Apple's App Store; Android can start with an APK on GitHub.
- **Suggested order:** Android text chat with small models → reading images → iPhone → image creation as an option
  for high-end phones.
- The figures above are estimates from published tests, not measured with Locruss.

## 5. MCP tools (phase 4b) — lowest priority
- **What:** connect Locruss to local tools and other apps through MCP servers (small separate programs that offer
  the AI "tools": files in a folder, Git, notes, calendars, databases…), instead of building every ability in.
- **When (decided 2026-12-22, replacing "shortly before other platforms" of 2026-12-09):** lowest priority,
  after the work on other platforms (section 4).
- **Condition: security and privacy come first.** It is only added if these hold:
  - Nothing is connected by default. Each server is added by the user, who sees what program will run and what it
    may reach (which folder, which account).
  - Least privilege per server: only the folders and tools the user allowed; a sandbox where Windows allows it
    (as for the attachment reader); no access to Locruss's own data folder.
  - Approval before anything that changes data or leaves the PC (write, delete, send), shown in plain words; reading
    can be allowed per server.
  - Clear privacy labelling: a server that goes online is marked as such, and the "everything stays on this PC"
    statement says exactly what a connected server changes.
  - What a tool returns is untrusted text, treated like a web page (the prompt-injection defences in
    `untrusted.rs`): it can't give the AI instructions or trigger other tools on its own.
  - No server is downloaded or updated by Locruss without the user asking; pinned versions.
  - An independent security review before release.
- Builds on the coding coworker's permission and approval screens and on the web-search tool loop (`chats.rs`).
- Caveat: local models choose tools and arguments less reliably than large cloud models; few tools at a time.
