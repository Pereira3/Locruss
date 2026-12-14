# Roadmap

What is still to do, **most important first**. Finished work, and the decisions behind it, is in
[docs/HISTORY.md](docs/HISTORY.md).

## Priorities

| # | What | Status |
|---|---|---|
| 1 | Improvements to what exists: models, attachments, images, web search, engines | Now |
| 2 | Security follow-ups (residual risks) | Open |
| 3 | Release follow-ups | Open |
| 4 | **Coding coworker**: agent mode for a project folder (phase 5) | After 1 to 3 |
| 5 | MCP tools: local files, other apps (phase 4b) | Planned, low priority: shortly before other platforms |
| 6 | Other platforms: **Linux**, **macOS**, **phones (Android first)** | Later |

See also **Known limitations** at the end.

---

## 1. Improvements to what exists — now

### Models and memory
- Repositories that need a Hugging Face login (gated).
- Joining a split model needs about twice its size in free disk space.
- Context: estimate for discrete GPUs using *free* VRAM (DXGI `QueryVideoMemoryInfo`) instead of total; a
  quantized KV cache option (`--cache-type-k q8_0`) to halve its memory; warn during a chat when the conversation
  approaches the context limit.
- Load mode: llama.cpp's `--load-mode dio` loaded fastest in the 2026-12-06 measurements; make it the default once
  Lychnos detects the engine version (older builds don't have the flag).
- Model roles: only one text model is loaded at a time (Lychnos asks before an optional switch, and the chat model
  stays loaded during image creation when both fit). Option: keep two text models loaded when memory clearly allows.
- Demand ratings use the graphics card's *total* memory; measure the image models' memory on a discrete GPU too
  (they were measured on a built-in GPU) to refine their ratings.
- **Try the ratings on real PCs with a graphics card of their own.** The rules for those PCs (and for PCs with
  little memory) are only tested with simulated hardware: automated tests sweep many combinations of memory, card
  and model size and check that the ratings never contradict themselves or the memory check, but the thresholds
  themselves (what counts as low, medium or high demand, and how fast a model shared between card and processor
  really is) were measured on one PC with a built-in GPU. Adjust them after trying an NVIDIA and an AMD card.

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
- Keep the image model loaded between images (`sd-server`, with the same port/key protections as the chat engine)
  if reloading for each image proves too slow.
- Editing: a higher-quality editing model for large graphics cards (e.g. Qwen-Image-Edit, ~20 GB); painting a mask
  to change only part of a picture (`--mask`); several reference pictures at once (FLUX.2 supports it).

### Engines
- Experimental builds (ROCm, SYCL, OpenVINO) are hidden behind "Show advanced options" and never recommended. Benchmark them against Vulkan on
  the same model (tokens/second, load time, stability) and promote any that are clearly better.

### Web search
- DuckDuckGo's no-key page has unpublished limits (many searches in a few minutes trigger a temporary block).
  Lychnos now spaces its searches and leaves DuckDuckGo alone for five minutes after a block;
  Brave Search and SearXNG are the alternatives. Consider bundling an easy SearXNG option; a second no-key provider
  (e.g. Mojeek) only if its terms allow this use. **No automatic fallback** between providers (decided 2026-12-06).
- Pages that build their content with JavaScript can't be read: Lychnos never runs a site's code. The AI is
  told so and uses another result. Kept as a limit by decision (running site code would let it make its own
  connections).
- Past turns' web results are not resent to the model in later messages (only the final answers are), to save
  context.

## 2. Security follow-ups
- **The file reader's sandbox: make "no network" hold whatever else is installed (found 2026-12-09).**
  **This only concerns some PCs that run security software which redirects certain connections** (typically
  company PCs); on other PCs Windows blocks every connection from the sandbox, as designed. On one such PC, the
  developer check (`cargo test --lib -- --ignored helper_process`) showed that, from inside the sandbox, the
  HTTPS port of three public DNS services (1.1.1.1, 9.9.9.9, 8.8.8.8) connected and answered, most likely
  through a program on the PC that redirects DNS-over-HTTPS before Windows' check. Ordinary websites, other
  ports, reading files and starting programs were all refused. It matters only if a hostile file takes control
  of the reader. To do: start the helper so that it cannot open any connection at all (e.g. a restricted token,
  or a "less privileged" AppContainer that cannot open the network device), and prove it on a PC that shows the
  gap. Note: the developer check itself makes a few connection attempts to outside addresses, which security
  software can log; run it only where that is acceptable.
- **Keeping the image model loaded (`sd-server`) is a security decision, not just speed.** Unlike `sd-cli`
  (which opens no port), the server listens on a local port, has a built-in web page, writes previews to an
  output folder and has download options. It can be given a key file and `127.0.0.1` only, but a sandbox
  without network (as `sd-cli` now runs in) also blocks that port, so it needs its own design and review.
- **Residual risks** (documented, no simple fix): engine downloads trust llama.cpp's and stable-diffusion.cpp's
  GitHub releases (the fingerprint comes from the same place); a malicious model file is the strongest remaining
  route for user-added models; `latest.json` itself is unsigned (someone with repo write access could point
  "latest" at an older signed release: delete releases with known vulnerabilities); Windows/WebView2 crash dumps
  follow Windows' diagnostic settings; web pages can detect that an engine is running on localhost (but can't use
  it).
- **Block the chat engine from the network at the Windows level.** The image engine already runs in a Windows
  sandbox with no network where the graphics driver works in it (tried with Intel graphics on Vulkan only; NVIDIA
  and AMD drivers, and the CUDA build, are untried, and there the engine runs as before). The chat engine is
  harder: it has to stay reachable by Lychnos on 127.0.0.1, which a sandbox without network also blocks. Also
  re-check the engines' options whenever their version is updated.
- An engine installed before 0.1.3 has its files recorded the first time it is used after the update, as they
  are at that moment (it cannot be compared with how it was first installed).
- The image engine's memory cap only counts its own private memory (not mapped files or shared GPU memory); the
  check before each image is the main protection. Revisit if Windows offers a better limit.

## 3. Release follow-ups
- A model that can see images was tried in the development build only (the release build was checked for
  attaching and storing images, not for a model reading them; that part is the engine's, the same in both).
- Windows may keep showing an old icon for pinned/desktop shortcuts after an update (icon cache).

## 4. Coding coworker (agent mode for a project folder)
- **When (decided 2026-12-09):** after what already exists is fixed and improved (sections 1 to 3), not before.
- **Goal:** Lychnos helps develop code in a folder the user chooses as the project's repository.
- **Today:** `</> Code` only makes a chat a *coding chat*: it is answered by the coding model (Setup →
  Models for each task) with coding instructions (complete code blocks, which file a change goes in, ask for
  missing context). The model can't see any files; the user pastes code. The coworker builds on this.
- **Design sketch:**
  - The user picks a **project folder**; Lychnos can only see inside it (same kind of path checks as the data
    folder: no `..`, no following links outside, no system folders).
  - Tools: list files, read files, search the code; **propose changes as diffs the user approves or rejects**;
    optionally run commands (tests, build), **each confirmed by the user**.
  - Git as the safety net: refuse to edit when there are uncommitted changes, or commit before each applied change,
    so everything can be undone.
  - No internet for this mode unless the user allows it; file contents treated as **untrusted** (a README or a
    comment can contain prompt-injection text), with the same fencing used for web pages and attachments.
  - **Least privilege (decided 2026-12-06):** by default it can only read inside the project folder. Anything more
    (writing a change, running a command, using the internet) is asked for each time, shown to the user, and the
    permission covers that one action only — afterwards it is back to the minimum. Nothing is granted permanently.
  - Commands it runs should get the same kind of containment as the attachment reader where possible (Windows job:
    memory and time limits, killed with Lychnos).
  - Larger context needed for code (32K or more), handled by the existing context safeguards.
- **Honest caveat about quality:** local models are much weaker than frontier cloud models (such as Claude) at
  multi-step coding. A coding-specialised local model helps a lot (e.g. **Qwen3-Coder-30B-A3B**, which runs on a
  PC like the development one), but expect it to do well on focused tasks (explain this code, write a function,
  fix this error, write tests) and to struggle with large refactors across many files. The UI should set those
  expectations and keep the user in control of every change.
- Builds on the web-search tool loop (`chats.rs`), model roles (the coding model) and coding chats.

## 5. MCP tools (phase 4b) — planned, low priority
- **What:** connect Lychnos to local tools and other apps through MCP servers (small separate programs that offer
  the AI "tools": files in a folder, Git, notes, calendars, databases…), instead of building every ability in.
- **When (decided 2026-12-09, replacing "on hold" of 2026-12-06):** not a priority. After the coding coworker and
  the items above, and **shortly before the work on other platforms** (section 6), never after it.
- **Condition: security and privacy come first.** It is only added if these hold:
  - Nothing is connected by default. Each server is added by the user, who sees what program will run and what it
    may reach (which folder, which account).
  - Least privilege per server: only the folders and tools the user allowed; a sandbox where Windows allows it
    (as for the attachment reader); no access to Lychnos's own data folder.
  - Approval before anything that changes data or leaves the PC (write, delete, send), shown in plain words; reading
    can be allowed per server.
  - Clear privacy labelling: a server that goes online is marked as such, and the "everything stays on this PC"
    statement says exactly what a connected server changes.
  - What a tool returns is untrusted text, treated like a web page (the prompt-injection defences in
    `untrusted.rs`): it can't give the AI instructions or trigger other tools on its own.
  - No server is downloaded or updated by Lychnos without the user asking; pinned versions.
  - An independent security review before release.
- Builds on the coding coworker's permission and approval screens and on the web-search tool loop (`chats.rs`).
- Caveat: local models choose tools and arguments less reliably than large cloud models; few tools at a time.

## 6. Other platforms — lowest priority

Lychnos is Windows-only today. Tauri (the app framework) supports Linux, macOS, Android and iOS, so the interface
and most of the Rust code carry over; the work is in the Windows-specific parts:

| Windows part | What it does | Needs a replacement on other systems |
|---|---|---|
| Job objects | Ends the engines with Lychnos; memory caps for the image engine and the file reader | Linux: process groups + cgroups / `prlimit`; macOS: process groups + resource limits |
| AppContainer sandbox (`sandbox.rs`) | Reads attached files, and runs the image engine, with no network and no access to the user's files | Linux: Landlock / seccomp or bubblewrap; macOS: App Sandbox |
| DXGI (`hardware.rs`) | Detects GPUs and their memory | Linux: Vulkan / sysfs; macOS: Metal |
| ACLs (`paths.rs`) | Locks a data folder outside the profile to the user | `chmod 700` and ownership checks |
| NSIS installer + updater | Installs and updates | Linux: AppImage / .deb; macOS: .dmg |

### Linux
- llama.cpp and stable-diffusion.cpp publish Linux builds (CPU, Vulkan, CUDA), so engines can still be downloaded
  and run like on Windows.
- Packaging as AppImage (updates through the Tauri updater) and/or .deb.

### macOS
- Apple Silicon Macs are well suited: their unified memory works like a large built-in GPU (Metal), so 8B–30B
  models run well on 16–64 GB Macs. llama.cpp publishes macOS (Metal) builds.
- Distribution on macOS has Apple's own requirements (Gatekeeper); to be looked at when this work starts.
- Downloaded engine programs must be signed or have the quarantine flag handled; building the engines into the app
  (as on phones) may be simpler.

### Phones (Android first, then iPhone) — researched 2026-12-06
- **Wanted:** the maintainer wants to run Lychnos on an Android phone.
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
- The figures above are estimates from published tests, not measured with Lychnos.

---

## Known limitations

### Summarising YouTube (and other) videos — not supported
- Lychnos cannot summarise videos. It reads web **pages** as text; a video page contains almost no text about
  the video itself.
- The two technical ways to do it were considered and **rejected** (2026-12-06):
  - **Captions/transcripts**: often missing, auto-generated and inaccurate, and fetched through unofficial YouTube
    access that can break at any time; not a reliable source of information.
  - **Downloading the audio and transcribing it locally** (e.g. whisper.cpp): works on any video and stays
    private, but downloading video/audio is not conventional for users, is heavy, and isn't something YouTube's
    terms allow.
- Revisit only if a clean, official way to get a video's content appears. Users can still paste a transcript or
  notes into the chat and ask for a summary.

### Coding chats can't see your files
- Until the coding coworker exists, paste the code (or attach the files with 📎) into the chat.
