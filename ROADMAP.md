# Roadmap

What is still to do, **most important first**. Finished work, and the decisions behind it, is in
[docs/HISTORY.md](docs/HISTORY.md).

## Priorities

| # | What | Status |
|---|---|---|
| 1 | Improvements to what exists: models, attachments, images, web search, engines | Now |
| 2 | Security follow-ups (residual risks) | Open |
| 3 | Release follow-ups | Open |
| 4 | **Coding coworker**: agent mode for a project folder (phase 5) | Steps 1 to 3 built (2 and 3 not yet released) |
| 5 | Other platforms: **Linux first**, then macOS and phones (Android first) | Linux: a first version runs (tried in Ubuntu under WSL only; no sandbox yet, see section 5) |
| 6 | MCP tools: local files, other apps (phase 4b) | Lowest priority |

See also **Known limitations** at the end.

---

## 1. Improvements to what exists — now

### Models and memory
- Repositories that need a Hugging Face login (gated).
- Joining a split model needs about twice its size in free disk space.
- Model roles: only one text model is loaded at a time (Locruss asks before an optional switch, and the chat model
  stays loaded during image creation when both fit). Keeping two loaded was looked at and dropped (2026-12-22).

### Attachments
- Old Office formats (.doc, .xls, .ppt). In Excel and OpenDocument files, charts and pictures are not read; in
  OpenDocument files, speaker notes, comments and text kept by tracked changes are read along with the rest.
- Scanned PDFs: pages are added as images when each page is a JPEG, a plain picture or a black-and-white fax
  encoding (CCITT Group 4, one-dimensional Group 3), up to 10 pages. Not yet: JBIG2 (no decoder to rely on),
  two-dimensional Group 3, JPEG 2000, scans with a hidden text layer of poor quality, OCR,
  pages stored as several strips (only the largest is used), and scans whose pictures are defined on the page
  tree or inside a form.
- Images inside documents; choosing pages of a scanned PDF (its first 10 pages are used) or of a Word file.

### Creating images
- Editing: painting a mask
  to change only part of a picture (`--mask`); several reference pictures at once (FLUX.2 supports it).

### Voice
- **Dictation** (speech to text) is built, not yet released.

### Engines
- Experimental builds (ROCm, SYCL, OpenVINO) are hidden behind "Show advanced options" and never recommended.
  Benchmark the Intel ones (SYCL, OpenVINO) against Vulkan on the same model (tokens/second, load time,
  stability) and promote any that are clearly better.

### Web search
- DuckDuckGo's no-key page has unpublished limits (many searches in a few minutes trigger a temporary block).
  Locruss now spaces its searches and leaves DuckDuckGo alone for five minutes after a block;
  Brave Search and SearXNG are the alternatives. Consider bundling an easy SearXNG option; a second no-key provider
  (e.g. Mojeek) only if its terms allow this use. **No automatic fallback** between providers (decided 2026-12-06).
- Pages that build their content with JavaScript can't be read: Locruss never runs a site's code. The AI is
  told so and uses another result. Kept as a limit by decision (running site code would let it make its own
  connections).
- Past turns' web results are not resent to the model in later messages (only the final answers are), to save
  context.

## 2. Security follow-ups
- **Residual risks** (documented, no simple fix): engine downloads trust llama.cpp's and stable-diffusion.cpp's
  GitHub releases (the fingerprint comes from the same place); a malicious model file is the strongest remaining
  route for user-added models; `latest.json` itself is unsigned (someone with repo write access could point
  "latest" at an older signed release: delete releases with known vulnerabilities); Windows/WebView2 crash dumps
  follow Windows' diagnostic settings; web pages can detect that an engine is running on localhost (but can't use
  it); the record of an engine's files, checked before each start, is kept in the engine's own folder (anything
  able to change the engine's files could rewrite it wherever it is kept).
- Both engines run in a Windows sandbox with no network where the graphics driver works in it (otherwise the
  user is asked once, with what it means, before they run without it; Setup says which). Re-check the engines' options whenever their version is updated.
- An engine installed before 0.1.3 has its files recorded the first time it is used after the update, as they
  are at that moment (it cannot be compared with how it was first installed).
- The image engine's memory cap only counts its own private memory (not mapped files or shared GPU memory); the
  check before each image is the main protection. Revisit if Windows offers a better limit.

## 3. Release follow-ups
- Windows may keep showing an old icon for pinned/desktop shortcuts after an update (icon cache).

## 4. Coding coworker (agent mode for a project folder)
- **Goal:** Locruss helps develop code in a folder the user chooses as the project's repository.
- **Step 1, built (released in 0.2.0): reading a project.** In a coding chat (`</> Code`), *Add project folder*
  links one folder to the chat; the AI can list, read and search its files, and nothing else. Details in
  [docs/HISTORY.md](docs/HISTORY.md).
- **Step 2, built (not yet released): changes the user approves.** The AI proposes a change to a file or a new
  file; the chat shows it as a card with **Apply** and **Reject**, and nothing is written before Apply. Every
  applied change has **Undo** (and **Undo all** per answer). Automatic approval is a switch per chat, off by
  default. Details in [docs/HISTORY.md](docs/HISTORY.md).
- **Known limits of step 2:**
  - The AI cannot delete, rename or move files.
  - Undo is refused when the file was changed again after the change (by you, another program or a later
    change): undo the later change first, or use your editor or Git.
  - A change replaces one piece of text that must be found exactly once in the file; a local model sometimes
    gets that text wrong, and the change is then not made (the chat says so).
  - Only UTF-8 text files are changed.
  - With automatic approval, only files and folders whose name starts with a dot are still shown first. Files
    that tools run but that have no dot (`package.json` scripts, `Makefile`, `build.rs`) are written without
    asking, so it is for projects the user trusts (the switch says so).
  - Folders made for a new file stay when the file's creation is undone.
- **Step 3, built (not yet released): commands the user approves.** The AI proposes one command (tests, a build,
  `git status`); the chat shows the exact program and arguments with **Run**, **Run with internet access** and
  **Don't run**. Asked every time: automatic approval of file changes never covers commands. Details in
  [docs/HISTORY.md](docs/HISTORY.md).
- **Known limits of step 3:**
  - **Commands do not run in the Windows sandbox.** Developer tools (Python, Git, npm, cargo) need the user's
    own folders and settings, which the sandbox can only be given by changing who may use those folders. A
    command therefore runs as the user, with the user's rights: the protection is that the user reads and
    approves each one.
  - **"Offline" is a request, not a block.** *Run* points proxy settings nowhere and tells pip, npm, cargo, Git
    and others to work offline; a program that ignores those settings can still reach the internet.
  - One program with its arguments per command: no pipes, redirection or chaining, and no shells.
  - A command can't be answered (no input) and is ended after five minutes.
  - **A downloaded project can make a tool start other programs.** Git settings inside the project's `.git`
    (shortcuts, an outside diff program, hooks), scripts in `package.json`, a `Makefile` or `build.rs` all run
    when the matching command is approved. Only run commands in projects you trust.
  - The model sometimes proposes commands nobody asked for. Each one still needs a click.
- **Limits that stay:** no web in a project chat; file contents and names are untrusted text for the model
  (fenced like web pages and attachments); a project folder needs a coding model.
- **Known limits of step 1:**
  - Answers must be checked against the code. In a trial of six questions (2026-12-15, Qwen3-Coder 30B-A3B,
    16K context) the model looked before answering every time and invented nothing, but one answer had a wrong
    detail and two were incomplete because the room for files ran out.
  - The room for files depends on the context size: with 16K, about two or three file parts per answer.
- **Honest caveat about quality:** local models are much weaker than frontier cloud models at multi-step
  coding. Expect focused tasks to work (find where something is, explain this code, fix this error, write a
  function or a test) and large changes across many files to struggle. The UI keeps the user in control of
  every change.

## 5. Other platforms — Linux next

Locruss is released for Windows only; a first Linux version runs (below). Tauri (the app framework) supports
Linux, macOS, Android and iOS, so the interface and most of the Rust code carry over; the work is in the
Windows-specific parts:

| Windows part | What it does | Needs a replacement on other systems |
|---|---|---|
| Job objects | Ends the engines with Locruss; memory caps for the image engine and the file reader | Linux: process groups + cgroups / `prlimit`; macOS: process groups + resource limits |
| AppContainer sandbox (`sandbox.rs`) | Reads attached files, and runs the image engine, with no network and no access to the user's files | Linux: Landlock / seccomp or bubblewrap; macOS: App Sandbox |
| DXGI (`hardware.rs`) | Detects GPUs and their memory | Linux: Vulkan / sysfs; macOS: Metal |
| ACLs (`paths.rs`) | Locks a data folder outside the profile to the user | `chmod 700` and ownership checks |
| NSIS installer + updater | Installs and updates | Linux: AppImage / .deb; macOS: .dmg |

### Linux — a first version runs (2026-12-22)
Built and tried in **Ubuntu 24.04 under WSL** on the development PC, as an ordinary user. It has not run on a
Linux PC of its own: nothing here says how it behaves with a graphics card, on a real desktop or on another
Linux system.

- **What works there:** the app builds and starts; the first-run screen and the data folder (private to the user,
  `~/.local/share/LocrussData`); hardware shown; the chat engine (llama.cpp, CPU and Vulkan builds) and the image
  engine (stable-diffusion.cpp, CPU and Vulkan builds) offered from their Linux downloads, verified and unpacked;
  model downloads; starting the engine and chatting; commands in a coding chat (ended with everything they
  started, on Stop, at the time limit and when Locruss closes).
- **No sandbox on Linux yet.** On Windows the engines and the file reader run in a sandbox; on Linux there is
  none, so:
  - An engine runs with the user's own rights, after a question that says so (asked once; Setup takes the answer
    back). It gets a reduced environment (no keys or tokens other programs keep there), listens only on this PC
    behind a key, and the system ends it when Locruss ends, however Locruss ends.
  - **PDF, Office and image files can't be attached**, **dictation is not there** (whisper.cpp publishes no Linux
    program either) and **a model that comes in several files can't be added**: Locruss only does these inside a
    sandbox. Text files can be attached.
- **Other limits of this first version:**
  - No NVIDIA (CUDA), AMD (ROCm) or Intel (SYCL, OpenVINO) engine builds: an NVIDIA or AMD card is used through
    the Vulkan build.
  - A graphics card's memory is only known for AMD cards (from the driver) and NVIDIA cards (from `nvidia-smi`);
    otherwise models are sized by the PC's memory.
  - A command's memory, and the image engine's when it runs without a sandbox, are not capped. A program that a
    command starts and that leaves the command's group on purpose is not ended with it; if Locruss crashes (not:
    closes), the command is ended but not what it had started.
  - Locruss does not update itself: only a `.deb` package can be built (`npx tauri build` on Linux), and the
    release workflow still builds for Windows only.
  - The engines are built for Ubuntu (chat: 22.04 or later; images: 24.04 or later). On a system with older
    libraries the engine's test at install fails with the reason.
- **Next:** (1) a Linux sandbox for the engines and the file reader (Landlock or bubblewrap; the WSL kernel has
  no Landlock, so it cannot be built on the development PC as it is); (2) memory caps (cgroups); (3) packaging
  that updates itself (AppImage) and a Linux job in the release workflow.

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

## 6. MCP tools (phase 4b) — lowest priority
- **What:** connect Locruss to local tools and other apps through MCP servers (small separate programs that offer
  the AI "tools": files in a folder, Git, notes, calendars, databases…), instead of building every ability in.
- **When (decided 2026-12-22, replacing "shortly before other platforms" of 2026-12-09):** lowest priority,
  after the work on other platforms (section 5).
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

---

## Known limitations

### Summarising YouTube (and other) videos — not supported
- Locruss cannot summarise videos. It reads web **pages** as text; a video page contains almost no text about
  the video itself.
- The two technical ways to do it were considered and **rejected** (2026-12-06):
  - **Captions/transcripts**: often missing, auto-generated and inaccurate, and fetched through unofficial YouTube
    access that can break at any time; not a reliable source of information.
  - **Downloading the audio and transcribing it locally** (e.g. whisper.cpp): works on any video and stays
    private, but downloading video/audio is not conventional for users, is heavy, and isn't something YouTube's
    terms allow.
- Revisit only if a clean, official way to get a video's content appears. Users can still paste a transcript or
  notes into the chat and ask for a summary.
