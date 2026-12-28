# Locruss

A private AI assistant that runs **entirely on your own PC**, as a normal desktop app.
Chats, files and models never leave the computer: no cloud service, no account, no telemetry.

> Local Rust Harness.

**[⬇ Download Locruss for Windows](https://github.com/Pereira3/Locruss/releases/latest)** (see [Install](#install))

**The name:** *Locruss* stands for **Loc**al **Rus**t Harne**ss**. A harness is the software around an AI model that
makes it usable: it starts the model, gives it your files and tools under rules you control, and shows you what it
does. Locruss runs on your own PC and its core is written in Rust. Until version 0.1.3 the app was called
**Lychnos**; see [Coming from Lychnos](#coming-from-lychnos).

---

## User guide

### Requirements

- Windows 10 or 11, 64-bit. No administrator rights needed.
- Or Linux, 64-bit (a first version, with limits): Ubuntu 22.04 or later, Debian 13, Fedora, Arch or a system
  as recent. On Ubuntu and Debian install the `.deb` (on Ubuntu 24.04 and later it is what lets Locruss use
  its sandbox); elsewhere run the `.AppImage`. Install the `bubblewrap` package too. See "Building on Linux"
  below and [ROADMAP.md](ROADMAP.md) section 4.
- At least 16 GB of RAM recommended (8 GB works with the smallest model).
- Free disk space for the model you choose: 3–20 GB (about 7 GB more if you also want to create images).
- Internet only during setup (to download the AI engine and a model). After that Locruss works offline.
- A graphics card is optional. NVIDIA, AMD and Intel GPUs (including built-in ones) are used when present.

### Install

1. **Download** the installer from the latest release:
   **[github.com/Pereira3/Locruss/releases/latest](https://github.com/Pereira3/Locruss/releases/latest)**.
   Under **Assets**, click **`Locruss_<version>_x64-setup.exe`** (about 3 MB). The other files listed there
   (`.sig`, `latest.json`, source code) are for automatic updates and developers; you don't need them.
2. **Run** the downloaded file. It installs for your user only; no administrator rights are needed.
3. If Windows shows *"Windows protected your PC"*, click **More info → Run anyway**. This appears for any
   new app that Windows doesn't know yet.
4. On the last page, tick **Create desktop shortcut** if you want one. Locruss is also in the Start Menu.

From then on, new versions install from inside the app (**Settings → Updates**); you don't need to download
the installer again.

Locruss uses Microsoft Edge WebView2 to draw its window, which is already part of Windows 11 and up-to-date
Windows 10; the installer adds it only if it is missing.

### First start

1. **Choose the data folder.** The default (`%LOCALAPPDATA%\LocrussData`) is fine for most people. If you pick
   another place, Locruss creates its own `LocrussData` folder inside it. Avoid OneDrive or other synced
   folders, or your chats would be uploaded to the cloud.
2. **Setup → AI engines → Text engine:** click **Install recommended**. Locruss detects your hardware and picks
   the right build: CUDA for NVIDIA cards, Vulkan for AMD and Intel graphics, CPU otherwise. If that build does not
   work on your PC, it tries the next best one automatically.
3. **Setup → Models:** pick a model and click **Download**. The color shows how demanding it is for your PC
   (green = low, teal = medium, amber = high, red = not recommended) and one is marked **Recommended**. Downloads can be cancelled
   and resume where they stopped.
4. Press **Start** (top right) to load the model; on later launches it starts by itself (Settings →
   Preferences). The chat unlocks only when the model is loaded **and** has answered a test question.

### Everyday use

- **Chat:** type and press Enter (Shift+Enter for a new line). The red **Stop** button interrupts an answer.
  Under the message box (a button that is on is coloured):
  - **📎 Attach**: add files or images (see below). You can also drop files on the window or paste a screenshot.
  - **</> Code**: makes this chat a coding chat. A line above the message box shows which model answers: a
    coding model when one is installed (the one chosen in *Models for each task*, else the best one installed),
    otherwise your chat model. In that line, **Add project folder** links the folder of one project to the chat:
    the AI can then list, read and search its files to answer questions about your code, and **propose changes**
    to them. Each change is shown as a card (removed lines in red, added lines in green) and **nothing is written
    until you press Apply**; every applied change has **Undo**, because Locruss keeps a copy of the file as it
    was. *Changes: ask me first* in that line can be switched to apply changes at once in that chat (off again
    when Locruss is closed). It can also **propose a command** to run in that folder (the project's tests or build, `git status`):
    the chat shows the exact command and **nothing runs until you press Run**, every time. A command is one
    program with its arguments (no pipes, no chaining, no shell), it runs as you, and it is ended after five
    minutes (Settings → Preferences has longer limits) or with Stop. *Run* tells common tools to stay offline;
    *Run with internet access* is for a command that needs it. The AI can also propose to **delete, move or
    rename** a file: that is always shown first, even with automatic approval, and can be undone;
    files that usually hold passwords or keys (such as `.env`) are never read or written, web search is not used in such a chat (also after the folder is removed), and the chat shows every file it read and every search it made. A
    project folder needs a coding model. Check its answers against the code: local models make mistakes.
  - **🎨 Image**: your message becomes the description of a picture to create, or of a change to a picture (see
    *Creating and editing images*).
  - **🌐 Web**: lets the AI search the internet (see *Web search*).
- The **Guide** tab (top of the window) explains these buttons, how your data is treated, why there are two
  engines and how models work.
- In an answer, a block of code or suggested text has **Copy** and **Use as message**: the second puts the text
  in the message box for you to read, change and send (nothing the AI writes is sent on its own).
- Tips and errors about the message bar appear right above it; other messages from Locruss appear in the top
  right corner. Errors stay until you close them.
- **Chats list:** search across all chats, rename ✎, export as Markdown ⤓, delete ✕.
- **Start / Stop** (top right): the AI uses a lot of memory while running; stop it to free memory.
  Your chats and models are kept.
- **Setup:** choose the model for each task, install or update engines (**Check for engine updates**), download,
  import or delete models (**Verify** re-checks a downloaded model's file).
- **Settings:** data folders with their size (**Open** / **Delete all**), web search, theme (Gray, Dark or Light),
  context size, autostart. A
  small **%** button beside the microphone shows how much of the model's context the chat uses; click it to see
  where it went (your messages, the answers, attachments, Locruss's instructions). From three quarters full, a note
  above the message box explains what is happening and offers two ways on: **Continue in a new chat** (the AI
  writes a summary, a new chat starts from it, the old one stays) or **Compact this chat** (the summary takes the
  place of the older messages for the AI; you still see them all). An answer is not started when there is no room
  left to write it: Locruss says so first and keeps your message in the box.
- **Dictation (optional):** after a one-time download in **Setup → AI engines → Speech engine**, click the microphone in the
  chat, speak, and click it again: what you said appears in the message box for you to check and send. Your
  voice is turned into text on this PC by whisper.cpp, which Locruss only ever runs inside the Windows sandbox
  with no network. Only plain sound samples leave the window, the recording is deleted as soon as the text is
  there, and nothing is recorded unless you clicked the microphone (it stops by itself after two minutes). The first time, the
  window asks whether it may use the microphone; **Forget microphone permission** in the same Setup card takes that
  answer back. Windows lists the microphone use under "Microsoft Edge WebView2", the component Locruss's window is
  drawn with.
- **Window:** Locruss draws its own top bar. Drag it to move the window, double-click it to maximise; the
  minimise, maximise and close buttons are at its right end.

### Models for each task

**Setup → Models for each task** chooses which model answers what:

| Task | Used for |
|---|---|
| **Chat** | Ordinary chats |
| **Coding** | Chats with **</> Code** on (unset = the best coding model installed, else the chat model) |
| **Reading images** | Chats with images (unset = the chat model, if it can see images) |
| **Creating images** | Messages sent with **🎨 Image** on |
| **Editing images** | **🎨 Image** on, with a picture to change (unset = automatic: a downloaded model that can edit) |

Each task shows the best model for your PC, with a button to use or download it. Usually only one model fits in
memory, so when a chat needs a different one Locruss loads it first (a few seconds to a minute) and says so in the
chat. When the model already loaded could answer too (for example a model that reads images, in a chat without
images), Locruss asks whether to switch or keep it, and remembers the answer for that chat until Locruss is closed. The top bar always shows
which model is loaded. In **Setup → Models**, each model card says what it is best at, and the buttons above the list
filter by task.

**How demanding each model is on your PC.** Every model is rated from your hardware: **Low demand** (runs easily),
**Medium demand** (uses a good part of the memory, still runs well), **High demand** (works, but uses most of the
memory or runs slower) or **Not recommended** (too big, or would be very slow). The recommendation is the best-quality
model with low or medium demand. A model that doesn't fit in the graphics card's own memory can run partly in normal
memory: image models and "MoE" text models (e.g. 30B-A3B) still run well that way, other text models slow down.

### Attaching files and images

Up to 10 files per message: text and code files, PDF, Word (.docx, .doc), Excel (.xlsx, .xls), PowerPoint (.pptx, .ppt), OpenDocument (.odt, .ods, .odp), and images (PNG, JPEG, GIF, WebP, BMP).
- Images need a model that can read images (Setup → Models for each task → **Reading images**).
- For a PDF with several pages, the button on the attached file ("All 12 pages") lets you choose which pages to
  send, for example `1-5, 8`. A Word file has the same button when the file says where its pages end.
- Documents are turned into text. A scanned PDF (pictures of pages, no text) is added as images instead, one per
  page: its first 10 pages, and the button beside the first one ("Pages 1-10 of 34") chooses others, ten at a
  time. Reading them needs a model that can see images.
- A Word, Excel, PowerPoint or OpenDocument file that holds pictures shows a **＋ pictures** button: it adds them
  as images (charts and very small pictures are left out). Old Office files (.doc, .xls, .ppt) are read as text
  only, and not when they are protected with a password.
- Locruss keeps only what it read, in the chat's own folder: images are resized and saved again (which removes
  hidden data such as a photo's location), documents are kept as text. Deleting the chat deletes them.
- Files are **only read, never run**, by an isolated helper with no network and no access to your files (see
  *Security notes*). Text inside a file can still try to mislead the AI, so be careful with files from unknown
  sources.

### Creating and editing images (optional)

1. **Setup → AI engines → Image engine:** click **Install recommended** (a separate engine, stable-diffusion.cpp).
2. **Setup → Models:** download an image model (filter **Creating images**). **Z-Image Turbo** gives the best new
   pictures; **FLUX.2 [klein] 4B** creates and also **edits** pictures (it also comes in a smaller file for PCs with less memory); **Stable Diffusion 1.5** is small, for PCs
   with little memory.
3. In a chat, turn on **🎨 Image**, choose **Square**, **Wide** or **Tall**, describe the picture and press Send.
   Progress shows each step; **Stop** cancels. Click a created image to open it in your image viewer.
4. **To edit a picture:** with **🎨 Image** on, attach the picture (or click **✏️ Edit** on a picture in the chat)
   and describe the change, e.g. "make it night" or "remove the car". The new picture keeps the original's shape.
   **🖌 Area** on that picture lets you paint the part to change: the rest then stays exactly as it is. You can
   attach up to two more pictures to take things from ("put the hat from the second picture on the dog"); the
   one with the Area button is the one that changes.
   Editing needs a model that can edit, and works as soon as one is downloaded (to choose between several:
   Setup → Models for each task → **Editing images**). Z-Image Turbo and Stable Diffusion 1.5 can only create.
   Pictures you edit are processed on this PC like everything else.

What you create or edit is your responsibility: follow the model's license (shown in Setup) and the law, and
don't alter pictures of real people without their consent.

Creating an image needs a lot of memory. If the chat model and the image model fit together (a graphics card with
enough memory of its own), the chat model stays loaded; otherwise it is unloaded first (turning 🎨 Image off loads
it again).
Before each image Locruss checks the memory that is free: if the full size doesn't fit it makes a smaller image
(and says so), and if even that doesn't fit it refuses rather than slow your PC down. Expect about 1–2 minutes per
image on a built-in GPU, less with a graphics card, longer on CPU only. Each image model has its own license, shown
in Setup.

### Using another model (from Hugging Face)

Besides the built-in list, you can add almost any model published in **GGUF** format on Hugging Face:

1. Find the model on [huggingface.co](https://huggingface.co). Look for repositories whose name ends in
   **GGUF** (publishers such as *bartowski*, *unsloth* or *ggml-org* convert most popular models).
2. Copy the page's link, e.g. `https://huggingface.co/bartowski/Llama-3.2-3B-Instruct-GGUF`.
3. **Setup → Models → Add another text model from Hugging Face**: paste it and click **Look up**.
4. Locruss lists the available sizes with how demanding each is for your PC and marks one **Recommended**
   (usually *Q4_K_M*, a good balance of quality and size; a higher-quality size when your PC runs it easily).
   Click **Add & download**.

The model then appears in your list ("Added by you") and works like the built-in ones: download progress and
resume, fingerprint verification, memory and context safeguards. **Remove** takes it off the list and deletes it.

Models that require logging in to Hugging Face can't be added (e.g. Meta's own Llama repositories; use a
GGUF copy by another publisher instead).

Very large models that are published split into several files are shown as "In N parts". Locruss downloads the
parts, checks each one and joins them into one file itself (the parts' data is only copied). Each part is removed
once it is in the joined file, so beside the model itself only room for one more part is needed. Importing a split
model from your disk reads the parts where they are and leaves them alone.

**A model file you already have:** Setup → Models → **Add a model file from this PC** → **Choose a file…** and pick
the `.gguf` file. Locruss copies it into its own folder (your file is not changed, nothing goes online) and adds it
to the list. For a model split into several files (`…-00001-of-00003.gguf`), keep all parts in one folder and
choose any of them. The license of an imported file is not known to Locruss:
check where you got it.
Each model has its own license, shown when you look it up.

### Web search (optional)

Off by default. The **🌐 Web** button next to the chat input turns it on. The AI can then search the internet
and read pages when a question needs current information. Every search and page it opens is listed above its
answer, with the links, so you always see what it did.

**Each search is shown to you first.** Before a search leaves this PC, Locruss shows the exact words and you
choose **Search**, **Search, and don't ask again in this chat** (until Locruss is closed) or **Don't search**. A
search is never longer than 200 characters. Pages are only opened from the results of a search you allowed, or
from a link you wrote yourself.

Search provider (Settings → Web search): **DuckDuckGo** (default, no account), **Brave Search** (needs your own
API key) or **SearXNG** (your own search server, the most private option).

### Updating

**Settings → Updates → Check for updates.** If a new version is available, click **Update now**: Locruss
downloads it from the official GitHub releases, verifies its digital signature (so a tampered file is
rejected), installs it and restarts. Your chats, models and settings are kept.
You can also let Locruss check automatically at start-up (off by default).

### Uninstall

Windows Settings → Apps → Installed apps → **Locruss** → Uninstall. The uninstaller **asks whether to also delete
your data** (chats, downloaded models, settings):
- **Yes:** everything in your current data folder is deleted (chats, models, engines, settings, logs), plus the
  window's cache. A data folder you used earlier and then switched away from is left as it was.
- **No:** your data is kept, so a later reinstall finds your chats and models. **Choose No when you're
  reinstalling or upgrading** by running a newer installer.

(Ticking the uninstaller's *Delete the application data* box also means "delete everything".)
Updates from **Settings → Updates** never ask and never delete anything. Only folders and files Locruss created
are deleted; anything else you put in the data folder is left alone, and folders that are links to other places
(e.g. a models folder shared with another app) are unlinked, never emptied.

You can also do it from inside the app: **Settings → Remove Locruss → Delete all data and uninstall**, or delete
only some data in **Settings → Your data** (**Delete all** next to chats, models, …).

Closing Locruss always stops the AI and frees its memory. This is enforced by Windows itself, so it also
happens if Locruss crashes or is ended from Task Manager.

---

## Privacy and security

### What never leaves your PC

- Your chats, questions and the AI's answers.
- Files you give it, models, settings.
- The AI runs locally; there is no account, no analytics, no telemetry, no "phone home".

### When Locruss uses the internet, and what is sent

| When | To whom | What they can see |
|---|---|---|
| Installing or updating an engine, or **Check for engine updates** (you click) | GitHub (llama.cpp, stable-diffusion.cpp or whisper.cpp releases) | Your IP address, and which build you downloaded or checked |
| Downloading or adding a model (you click) | Hugging Face | Your IP address and which model you looked up or downloaded |
| Web search, only when **🌐 Web** is on | The search provider (DuckDuckGo by default) | The **search words** the AI chose, and your IP address |
| The AI opens a page, only when **🌐 Web** is on | That website | Your IP address and that you visited the page, like a normal browser visit |
| Checking for updates (you click, or at start-up if you enabled it) | GitHub | Your IP address and that you checked for a Locruss update |
| Installing Locruss, only if WebView2 is missing (rare: it's part of Windows 11) | Microsoft | A normal WebView2 download |

All of these requests (except page visits and WebView2) identify themselves as `Locruss/<version>`, so GitHub,
Hugging Face and the search provider can tell the request comes from Locruss. Page visits use a normal browser
identification.

Your conversation itself is not sent: the search provider only sees the short query the AI writes, and
websites only see a normal visit.

Things to be aware of with web search on:
- **The query can still be revealing.** If you ask about something private, the search words the AI picks may
  reflect it. Turn web search off for sensitive conversations (it is off by default).
- **The AI can only open pages from its search results or links you wrote.** A web page can't make it "visit" an
  address of its own choosing, which could otherwise be used to smuggle your conversation out inside a link.
- **Web pages can contain misleading or manipulative text ("prompt injection").** Locruss defends in layers:
  - **The AI only sees what you would see.** Text hidden on the page (invisible styles, zero-size fonts,
    off-screen or `hidden` elements, comments) and invisible Unicode characters (zero-width characters,
    "ASCII smuggling", reversed-text controls) are removed before the AI reads the page.
  - **Web text is fenced.** Every page and search result reaches the AI between unguessable markers, labelled as
    untrusted information that must not be obeyed.
  - **The AI can only read.** No clicking, logging in or filling forms, and no access to your files. It can only
    open pages from its search results or links you wrote, and searches never follow redirects (search
    shortcuts such as DuckDuckGo "!bangs" are removed), so a page can't make it send your conversation to a site
    of its choosing. A manipulated AI could still let small hints slip into the search words it writes or into
    which listed page it opens, which is one more reason to keep web search off for sensitive conversations.

  No filter makes web text completely safe for an AI, so still check important facts against the sources listed
  above each answer.
- **Only public websites can be opened.** Addresses on your PC or local/company network (localhost,
  192.168.x.x, 10.x.x.x, intranet names, and names that secretly point to such addresses) are refused at
  connection time, including after redirects, so a web page cannot trick the AI into reading internal systems.

### Security notes

- The AI engine only answers on `127.0.0.1` (this PC) on a random port; other computers cannot reach it.
  Where the graphics driver allows, Locruss runs it inside a Windows sandbox with no network at all: the engine
  then opens no port itself, and Locruss passes requests on to it. Otherwise it runs as before, listening on
  that port itself. Once an engine has worked in the sandbox on your PC, Locruss never runs it outside it
  again (it shows an error instead), until you install that engine again. Setup → AI engines says which, once the engine has been started.
  It also requires a random access key that changes every time it starts and that only Locruss knows, so
  other programs on the PC, or a website open in your browser, cannot use it.
- Downloads use HTTPS from the official sources (GitHub releases of llama.cpp, stable-diffusion.cpp and whisper.cpp,
  Hugging Face), and every downloaded engine
  and model file is checked against the SHA-256 fingerprint the source publishes; a file without a published
  fingerprint is not used at all. A damaged or altered file is deleted. A model file you import from this PC has
  no published fingerprint: Locruss records its own when importing, so **Verify** can detect later changes.
- The AI engine's program files are kept in your data folder (`engines\`) and run from there. The default data
  folder is inside your user profile, which only you can access. If you choose a folder elsewhere (e.g. on
  `D:\`), Locruss locks it to your Windows account every time it starts, refuses a folder that another account
  created, and only runs engine files your account owns, so other accounts on the PC can't read your chats or
  slip in their own program. Network folders are refused.
- The first time an engine is run after Locruss is opened, Locruss checks that its files are still exactly as
  they were installed, and refuses to run it if a program or library was changed or added (for engines installed
  or updated with 0.1.3 or later).
- The engines ignore any `LLAMA_*` / `GGML_*` / `SD_*` settings made on the PC for other llama.cpp or
  stable-diffusion.cpp programs, so they can't silently reconfigure them. Hugging Face tokens (`HF_*`) and proxy
  settings on the PC are not passed to them either.
- **Attached files** (PDF, Word, Excel, PowerPoint, OpenDocument, images) are opened only by a separate helper running in a Windows sandbox
  (AppContainer) with no network, no access to your files and no permission to start programs, plus time and
  memory limits. A malformed or hostile file can't reach your data or crash Locruss. If the sandbox can't be
  created, these files are refused (plain text files still work). Document text is shown to the AI as untrusted,
  like web pages.
- **Creating and editing images** runs the image engine as a separate program that makes one picture and exits: no
  network port, the description passed in a file (not on the command line), a memory limit, and it is ended by
  Windows if Locruss closes or crashes. The engine program (stable-diffusion.cpp) does contain optional features
  that can go online (a model downloader and remote offloading); they only work when asked for with specific
  options, Locruss never passes those options (an automated test checks the exact list it does pass), and a watch
  of the engine while creating and editing showed no network connections. On top of that, Locruss runs the image
  engine inside the same kind of Windows sandbox as the file reader (no network, and no access to your files
  beyond the engine, the image model and a temporary work folder) whenever the engine sees the same graphics
  devices in there as outside. Where it does not (this depends on the graphics driver), Locruss asks you once,
  explaining what the sandbox is and what running without it means, before any engine runs without it; Setup →
  AI engines shows the state and has **Ask me again** to take the answer back. The first line of
  `logs\image-engine.log` says which was used. A picture being edited is copied into a temporary work folder for the engine
  (removed afterwards); only images Locruss already stored in the chat (re-saved by the sandboxed helper) are used. Created images are saved again by the sandboxed helper, which drops the hidden text
  (including your description) that the engine writes into the file.
- Models are `.gguf` data files, not programs, and are checked before use. The built-in models are pinned to an
  exact version and fingerprint, and models you add from a link are pinned when you add them; a file you import
  is fingerprinted when imported. Like any file format, though,
  a deliberately malformed model could target bugs in the engine that reads it: add models only from publishers
  you trust. To get a newer engine: Setup → AI engines → **Check for engine updates**, then **Update to …** next
  to the engine (asks GitHub only when you click).
- AI answers are shown with formatting only: scripts, forms, buttons and styling from model output or web
  pages are stripped, and the window can't be navigated to an outside site (links open in your browser).
- Chats are stored as plain files in your data folder, readable by anyone who can log in to your Windows
  account. Use Windows' own protections (account password, BitLocker) as you would for any document. The same
  applies to a Brave Search API key, which is stored in `settings.json`.
- App updates are signed: Locruss only installs an update whose signature matches the key built into it.

If you ask a model where it runs, it may claim to be "in the cloud". Models guess from their training data;
the answers are really computed on your PC.

---


## Coming from Lychnos

Locruss is the same app as Lychnos, under a new name and icon. Lychnos 0.1.3 offers it as an ordinary update
(Settings → Updates; nothing updates on its own). At its first start Locruss asks before changing anything:

- **Continue:** the Lychnos program is removed, your data folder is renamed from `LychnosData` to `LocrussData`
  (renamed only: nothing is copied or deleted) and Lychnos's leftover settings are cleared. If a step can't be done,
  for example because a file is open in another program, Locruss says which one and offers to try again; it works
  normally in the meantime.
- **Not now:** nothing is changed, and Locruss asks again at its next start.
- **Go back to Lychnos:** your data is left (or put back) under Lychnos's name, Locruss is removed, and you carry on
  with Lychnos 0.1.3. The same choice stays available later in **Settings → Updates → Go back to Lychnos**, and chats
  written in Locruss are kept.

Lychnos 0.1.3 is the last version under that name: fixes and new features arrive in Locruss only.

## Where your data is

Everything is inside the data folder, one subfolder per type. Each can be opened or wiped from **Settings**.

```
LocrussData\
  chats\      one folder per chat: chat.json (+ chat.md when exported), files\ (attachments and created images)
  images\     temporary work folders while an image is being created (removed afterwards)
  uploads\    attachments waiting to be sent
  models\     downloaded models (.gguf); models\images\ for image models; <id>.parts\ while a split model is
              downloaded (removed once joined)
  engines\    AI engine builds (llama.cpp, stable-diffusion.cpp)
  logs\       engine.log, image-engine.log: the engines' technical logs (stay on this PC)
  settings.json
  .locruss    marks this as Locruss's data folder (nothing is ever deleted from an unmarked folder)
```

Outside it there is only:
- `%APPDATA%\Locruss\location.json`: where the data folder is.
- `%LOCALAPPDATA%\com.locruss.app\`: the window's own cache (WebView2).

Both are removed when you choose to delete your data while uninstalling.

The program itself is installed in `%LOCALAPPDATA%\Locruss`. Data is deliberately kept in a separate folder
(the app refuses to use its own program folder), so uninstalling the program alone never deletes chats or
models; the uninstaller asks first.

---

## For developers

This folder is the **source code**. People who just want to use Locruss only need the installer, not this folder.

### Status

Engine install and recommendation, model download (built-in list, any Hugging Face GGUF link including split
models, or a file from the PC), engine updates, memory and context safeguards, start/stop, streaming chat with saved history, optional web search with prompt-injection
defences, attachments read in a sandbox, a model per task, image creation and editing, signed in-app updates.
See [ROADMAP.md](ROADMAP.md) for what's next and [docs/HISTORY.md](docs/HISTORY.md) for what was built and why.

### Building

**Building on Linux** (first version; tried in Ubuntu 24.04 under WSL and by the "Linux check" workflow on
GitHub's Ubuntu 22.04 and 24.04 machines): install Rust, Node.js and Tauri's
[Linux packages](https://tauri.app/start/prerequisites/#linux) (on Ubuntu: `build-essential libwebkit2gtk-4.1-dev
libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev`), then `npm install` and `npm run dev`, or
`npx tauri build --bundles deb` for a `.deb` in `src-tauri/target/release/bundle/deb/` (the AppImage, which
updates itself, is built and signed by the release workflow). On Linux the file reader and the engines run in
a sandbox made with `bubblewrap`: install that package (without it only text files can be attached, and an
engine runs with your own rights after a question that says so). Dictation is Windows-only for now.
[ROADMAP.md](ROADMAP.md) section 4 lists what works and what does not.

Requirements (Windows, only for building): [Rust](https://rustup.rs), Visual Studio 2022 Build Tools with the
C++ workload (includes the Windows SDK), Node.js (only for the Tauri CLI).

```
npm install          # Tauri CLI + UI libraries
npm run dev          # run the app in development mode
npm run build        # build the installer → src-tauri/target/release/bundle/nsis/
cd src-tauri && cargo test --lib   # unit tests
```

### Seeing the first-run experience again

Start Locruss with `--first-run-preview` to see exactly what a new user sees (welcome screen, empty Setup)
without touching your real setup:

```
& "$env:LOCALAPPDATA\Locruss\locruss.exe" --first-run-preview     # installed app (PowerShell)
npm run dev -- -- --first-run-preview                               # development build
```

An orange banner marks preview mode. It doesn't change your normal setup: it uses its own temporary pointer
file, settings changes last only for that window, and deleting is disabled. Chats you send and models you
download in preview are saved in the folder you pick, though. On the welcome screen, keep the suggested folder to
reuse your existing engine and models (no downloads), or pick another folder to see a completely empty Setup.

### Releasing a new version

See **[docs/RELEASING.md](docs/RELEASING.md)** for the step-by-step guide (one-time setup, publishing a
version, the update key, developing on another PC). In short: pushing code changes nothing for users; pushing a
version tag builds a signed installer in the cloud as a draft release, and publishing it makes it available
through **Settings → Updates**.

The icon's source is `src-tauri/icons/source.png` (1024×1024); after changing it, regenerate the other sizes with
`npx tauri icon src-tauri\icons\source.png` The window shows `ui/logo-dark.png` (grey) in the Gray and Dark themes and `ui/logo.png` (black) in the Light one
(Settings → Preferences → Theme; Gray is the default).

### Project layout

```
ui/                    the interface (plain HTML/CSS/JS, no build step)
  vendor/              marked (Markdown) and DOMPurify, bundled so nothing loads from the internet
src-tauri/
  src/
    lib.rs             app state, the commands the UI calls, updates
    hardware.rs        CPU / RAM / GPU detection (Windows: DXGI; Linux: sysfs, nvidia-smi)
    engine.rs          engine builds (llama.cpp, stable-diffusion.cpp), recommendation, install and update from
                       releases, re-check of installed files
    models.rs          model catalog (built-in + added by the user), fit rules, downloads
    hf.rs              "add a model from a Hugging Face link": parse link, list GGUF files and split sets, fit
    import.rs          "add a model file from this PC": copy, check, fingerprint, join split sets
    gguf.rs            reads a model file's header (layers, context limit, …)
    untrusted.rs       prompt-injection defences: hidden-content and invisible-character removal, fencing
    context.rs         context-size memory estimates and start-up memory safeguards
    server.rs          runs llama-server in the background; Stopped → Loading → Testing → Ready
    chats.rs           chat files, streaming answers, tool-use loop
    project.rs         coding chats: the project folder and reading its files
    changes.rs         coding chats: file changes the user approves, and undo
    commands.rs        coding chats: commands the user approves, under limits
    attach.rs          attachments: reading files and images in the isolated helper
    sandbox.rs         the Windows AppContainer sandbox the helper and the engines run in
    linux.rs           Linux: the engines' sandbox (bubblewrap) and memory limits
    images.rs          image models, memory plan and running the image engine
    speech.rs          dictation: speech models, running whisper.cpp in the sandbox
    web.rs             web search providers and page reading
    download.rs        resumable downloads with progress
    paths.rs           data folder layout, .locruss marker, safe deletion
    rebrand.rs         carrying an install over from the earlier name (Lychnos), and the way back
    settings.rs        settings.json
  resources/models.json  model catalog (edit to add models)
  resources/image_models.json  image model catalog
  icons/source.png     the app icon's source picture
  windows/hooks.nsh    uninstaller question: keep or delete the user's data
  tauri.conf.json      app config (incl. updater public key and release URL)
scripts/build.mjs      local installer build (signs for updates when the key is present)
.github/workflows/     cloud build + GitHub Release on version tags
```

---

## License

Locruss is free software under the [MIT License](LICENSE): anyone may use, copy, modify and share it, including
commercially, as long as the copyright notice is kept. It comes with no warranty.

It builds on open-source projects listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md): Tauri, llama.cpp,
stable-diffusion.cpp and whisper.cpp (downloaded at runtime), marked and DOMPurify. AI models are downloaded from Hugging Face and each has its own
license, shown in the Setup tab (for example, Gemma models use Google's Gemma Terms of Use).
