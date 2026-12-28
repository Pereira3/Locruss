# History: what was built, and why

Finished work moved out of [ROADMAP.md](../ROADMAP.md) (which now lists only what is still to do). Kept here
because it records the design and security decisions behind each feature. Newest releases first in the summary.

## Summary

| Version | What |
|---|---|
| 0.3.0 (2026-12-22) | Coding coworker steps 2 and 3 (changes and commands the user approves, with undo); dictation; old Office files, scans drawn as pages, pictures inside documents; editing one part of an image; split models joined by Locruss; Stop at once; a first Linux version (sandboxed engines, memory limits, self-updating AppImage) |
| 0.2.0 | Renamed to Locruss; themes; own top bar; coding chats can read a project folder (coding coworker, step 1) |
| 0.1.3 (2026-12-14) | Guide tab and corner messages; importing a model file; split models from a Hugging Face link; Excel, PowerPoint and OpenDocument attachments; scanned PDFs as page images; choosing PDF pages; engine updates and re-check of engine files; DuckDuckGo pacing; a second, smaller editing model |
| 0.1.2 (2026-12-06) | Editing images (FLUX.2 [klein] 4B); demand ratings; fewer model switches |
| 0.1.1 (released 2026-12-06; in-app update from 0.1.0 verified on another PC) | Attachments (files and images) read in an isolated sandbox; model roles (a model per task); creating images (stable-diffusion.cpp) with memory safeguards; coding chats with their own model and instructions; search across chats; tokens/second; model Verify; more security hardening; redesigned chat bar and Setup |
| 0.1.0 | Engine install + recommendation, model download, memory/context safeguards, streaming chat, web search with prompt-injection defences, custom models from Hugging Face, signed in-app updates |

## Not yet released (from 2026-12-28)

### Context control: how full a chat is, and two ways to make room (2026-12-28)
- **Why:** people trying Locruss had answers stop in the middle and lost the thread of the chat; the one-line
  note above the message box (0.3.0) went unseen.
- **A button beside the microphone** shows the share of the model's context the chat uses (a ring and a
  percentage; amber from 75%, red from 90%). It opens a panel: used, free, **where it went** (Locruss's
  instructions, the summary, your messages, attached documents and images, the answers) and the two ways to make
  room. How the context works is explained in the Guide, which the panel and the note link to. The total is the engine's own count when it has answered; the split is an
  estimate from lengths, brought in line with that count.
- **The meter moves while an answer is written:** it starts from the chat's figure plus the new message, counts
  each token as it arrives, and is set to the engine's own count at the end of every step (`ChatEvent::Context`).
  During an answer it includes what the AI reads and thinks, which is not kept, so it can drop when the answer
  ends. Tried in the app: 180 → 637 while writing, 661 measured at the end.
- **The warning also comes during an answer**, from the moving figure: at 75% it says the answer is filling the
  context, at 90% that it is about to stop unfinished and that Stop and making room come first. The open panel
  moves too (bar, totals, and a line for what the answer has in view so far); its two buttons wait for the
  answer's end. Tried with a 4K context: the note appeared at 77% and turned red at 91% while a long answer was
  written, before it was cut at 100%.
- **The note from 75%** is now a box with the explanation and buttons (Continue in a new chat, Compact this
  chat, How does this work?, Not now). Closed, it returns at 90% and after the next answer.
- **Continue in a new chat:** the loaded model writes a summary (what the user wants, facts and decisions, what
  was done, what is open). It is not shown while it is written: a spinner beside the button, with Stop, and then
  the new chat opens (the same for compacting). A new chat, named "… (continued)", starts from it and keeps the
  coding mode and project folder; the old chat is untouched. Attachments are not carried over.
- **Compact this chat:** the same summary takes the place of the earlier messages in what the model is sent
  (`Chat.summary`, with the number of messages it stands for). The last question and answer stay as they are,
  unless they alone fill a quarter of the context. The user still sees every message; a card in the chat marks
  where the summary stands and shows its text. Compacting again sums up the summary and what came after.
- **The model gets the summary as an answer of its own** to a request for one, not as the user's or the system's
  words: what it sums up includes answers that drew on web pages and files, and must not gain standing. The text
  given to summarise is fenced, has the control words of chat models broken, and can't end its own block. Attached
  files are named in it, not repeated, and the summariser is told that only the user's own words count as what
  the user wants. A chat that read a project stays offline after either step.
- **An answer is not started without room for it:** before a message is saved, Locruss works out what would be
  left (the engine's count plus the new message) and refuses below an eighth of the context (at least 768, at
  most 4096 tokens), with the reason; the message stays in the box and the panel opens.
- **An answer the engine cuts at the end of the context says so**, with what to do, where before it simply ended.
  This can still happen to one very long answer; it is no longer silent.
- **Tried in the app** with a 4K context and Qwen3 30B: the button and note at 78% and 93%; the eighth message
  refused before it started; compacting brought the chat from 93% to about 35%, and a fact from the first message
  (a codename and a date) was still answered correctly, there and in the chat continued from it; an essay asked
  to be very long ended with the note and a full meter.
- **Reviewed** by an independent reviewer: nothing high, 3 medium, 9 low; all fixed but one low (a model that
  thinks regardless can leave a short summary, which then says it was cut short). The medium ones:
  - An answer cut off after reading web pages or project files marked the chat as 100% full, and the next message
    was refused, though what was read is not kept. The chat's own count is stored now, and the note says which of
    the two happened.
  - Text from an attached file reached the summary without its fence, and so the later chat as the AI's own
    notes: a file could plant "the user wants…". Files are now only named in what is summarised.
  - The text to summarise could be longer than the context (Japanese and similar, where a token is about one
    character; or hundreds of short messages), so making room failed exactly when needed. The length is now
    taken from the engine's own count for the chat, the oldest messages are left out when even shortened ones
    do not fit, and a failed attempt is tried once more with half.

### Linux: a command's background programs end with it; a check on real systems (2026-12-28)
- **A program an approved command leaves running in the background** (in a session of its own, so outside the
  command's process group) is now ended with the command, on Stop, at the time limit and when Locruss closes:
  the system group that carries the memory limit is given a name, and all of it is ended by that name. Where
  the system applies no such group (no systemd user session), it is as before. Tried in Ubuntu: a program
  started that way was gone after the command; the memory limit still works.
- **"Linux check"** (`.github/workflows/linux-check.yml`): GitHub's machines build and test Locruss on Ubuntu
  22.04 and 24.04 and try the sandbox and the memory limits there, and look whether the released AppImage and
  the engines find their libraries and start on Fedora, Debian 12 and 13, and Arch. Ubuntu in WSL cannot show
  what stock Ubuntu 24.04 does to sandboxes (the kernel part that restricts them is off there). No secrets,
  nothing published; results are notes on the run's page.
- **What the first runs showed, and what was done:**
  - Stock Ubuntu 24.04 refuses the sandbox (`bwrap: loopback: Failed RTM_NEWADDR: Operation not permitted`):
    the `.deb` now carries an AppArmor profile for `/usr/bin/locruss` that allows making sandboxes and
    restricts nothing (`src-tauri/linux/`). It is put in `/etc/apparmor.d` on installing only where the system
    can read such a profile, and taken away on removing (not on updating). The check showed that the sandbox
    tool Locruss starts comes under the same profile. An AppImage has no fixed path a profile could name.
  - Ubuntu 22.04's older `systemctl` did not know the option first used to end a command's group: the option
    was not needed and is gone.
  - Fedora and Arch have moved to OpenSSL 4; the chat engine (built on Ubuntu) needs OpenSSL 3. Debian 12 is
    too old for the image engine. An engine that does not start now says which library is missing and what to
    install (`what_linux_lacks`), instead of only the loader's words.
  - The released 0.3.0 AppImage starts on Fedora, Debian 13 and Arch.

## 0.3.0 (2026-12-16 to 2026-12-22)

### Linux: the engines' sandbox, memory limits and self-update; small fixes (2026-12-22)
- **Both engines run in a sandbox on Linux** (`linux.rs`, made with bubblewrap, like the file reader's): no
  network, no sight of other programs, the system's program files read-only, the engine's own folder and the
  model read-only, one folder to write in, the graphics card's devices passed in, a reduced environment. The
  chat engine listens on a socket file in that folder and Locruss passes connections on from a port of its
  own, exactly as on Windows (the same code). Before the first start Locruss checks that the engine starts in
  the sandbox and sees the same graphics devices as outside; if not, the user is asked before it runs without
  one, and an engine that has run in the sandbox is never run outside it again.
- **Memory limits on Linux** for approved commands and for the image engine: `systemd-run --user --scope`
  puts the program and everything it starts in a group with a ceiling. Locruss finds out once whether the
  system applies such a ceiling for ordinary users (it reads back the ceiling a test program got); where it
  does not, they run without one. A command the system ends this way says so.
- **The Linux AppImage updates itself**, from Settings, like the Windows app. The release workflow has a Linux
  job after the Windows one; both add their files and their entry in `latest.json` to the same draft. A copy
  installed from the .deb says it is updated by installing the new package.
- **Coding chats:** a rename that only changes capital letters (`readme.md` to `README.md`) now works on
  Windows, where both names are the same file; it is undone the same way.
- **Old Word files (.doc):** headers, footers, comments, endnotes and text boxes are read with the main text.
- **Documents:** the roadmap lists only what is still to do and real limits; ideas that were decided against,
  and things since fixed, are no longer in it (they stay in this history).
- **Tried in Ubuntu under WSL, as an ordinary user:**
  - the chat engine in the Linux app: Setup says it is blocked from the network; the engine's own network
    list holds only the loopback device, its environment five names, no file of the user's in sight; a chat
    answer came back; after Stop nothing was left running and its socket folder was gone;
  - a command under a 300 MB limit: small ones run, one that takes 600 MB is ended with the message;
  - the image engine: started inside the sandbox (no image was made there: no image model in that system);
  - self-update end to end, with a throwaway key and an update server on the same PC: the installed 0.2.0
    found 9.9.9, refused a copy with one byte changed (and stayed as it was), installed the real one,
    restarted, and then reported 9.9.9 with nothing newer.
- **Reviewed** by four independent reviewers (the Linux sandbox and limits; the coding and attachment
  fixes; the update set-up; the documents against the code): no high finding, 4 medium, 13 low. Fixed:
  - Breaking the control words of chat models no longer touches ordinary code: only whole marks, written
    exactly as models know them, are broken (`x |> f()`, `Vec<S>` and `a <| b` are left alone), more marks
    are known, and a change whose old text the model copied with a broken mark is still found. File names in
    what the model is told are treated the same way.
  - Both release jobs write the same "what is new" text into `latest.json` (the second one used to blank
    it), and that text carries the sentence for people still on Lychnos, which is where their app reads it.
  - Only a copy built as an AppImage and started from one updates itself.
  - Where the system forbids ordinary programs to make a sandbox (Ubuntu 24.04 and later by default), the
    message names the setting. The file reader started from an AppImage is given the libraries Locruss came
    with. The engine in the sandbox does not get the two session variables the memory limit needs.
  - Locruss only connects to the engine's socket itself, never to a link put in its place; the socket folder
    of an engine that ended by itself is removed; text tool calls are read in project chats only; a hostile
    .doc with very many fields no longer costs quadratic time.
  - Left as they are: a program a command starts that leaves the command's group on purpose is not ended
    with it; the sandbox's temporary folder has no size limit of its own.
- **The whole code reviewed** by six independent reviewers, one area each (the chat loop and web search;
  coding chats; the file reader and its sandbox; the engines; models, downloads and the data folder; the
  window's commands and interface): no high finding, 4 medium, 37 low. Fixed:
  - A site's own words could reach the model outside the fence, in an error text (the kind of content a page
    says it is, or the address a redirect ended at). Both are now left out, and error texts have the control
    words of chat models broken like everything else.
  - **Stop works at once**, also while the engine is still reading a long prompt and has written nothing
    (before, it waited for the first word). Tried in the app: about a quarter of a second in both cases.
  - On Linux a data folder of the user's choice was refused (the window joined the path the Windows way).
  - A git command says so on its card when the project's own Git settings or hooks name programs.
  - Coding chats, smaller ones: the search path of what a command starts leaves out the project's folders on
    Windows too; passphrases and webhook addresses are kept out of a command's environment; a private key
    is refused wherever it stands in a file; a file named like a build folder is searched.
  - The file reader on Windows gets a reduced environment (as the engines do), and a picture it leaves is
    checked to be a PNG of a plausible size before it is kept.
  - Questions in the chat (apply a change, search the web) take no click for their first half second, so a
    double click can't answer the next one; a chat can't be renamed while its answer is written; an update
    is not installed while something else is running; a file attached while a model loaded is kept if the
    send fails.
  - Model files: a file made to fill the memory with long texts no longer can; the parts of a split model
    must each say which part they are; a damaged settings file is kept as a copy before defaults replace it;
    "Delete everything" removes a linked folder's link on Linux; free space is read from the right disk.
  - The engine's port gives a connection fifteen seconds in all to send its request.
  - Left as they are (low): a short gap between a change's last check and its write; on Linux a graphics
    card whose memory the system does not report counts as none; on macOS nothing would end an engine if
    Locruss crashed (no macOS version exists yet); several defence-in-depth suggestions for the Windows job.
- **Not tried:** the file reader started from an AppImage on a system without WebKitGTK of its own;
  a Linux PC of its own with a graphics card (the sandbox passes the card's devices in, and
  falls back to asking if the engine does not see them); the workflow's Linux job (it runs at the next
  release: the release guide says what to check in the draft before publishing).

### The open list, worked through (2026-12-22)
Everything the roadmap listed as open was taken in one pass. What could be built and tried on the development
PC was; what could not is said in the roadmap with the reason.
- **Coding chats**
  - **Tool requests written as text.** Small coding models (tried: Qwen2.5-Coder 7B) often write a tool request
    as text (`{"name": …, "arguments": …}` in a code block or between `<tool_call>` marks) instead of making it.
    Locruss now reads those as requests when the block holds nothing but requests for tools offered in that
    step. They run like any other: the same checks and the same questions to the user. JSON loose in a sentence
    is never read as a request.
  - **Deleting, moving and renaming files**, each as a card the user approves, always shown first whatever the
    approval setting, and undone from the copy Locruss keeps. Folders made for a new file are removed again
    when the creation is undone (only the ones made, and only while empty).
  - **Automatic approval asks more often:** besides names starting with a dot, the files that tools run
    (`package.json`, `Makefile`, `build.rs`, `Cargo.toml`, scripts, build-tool project files) are shown first.
  - **Encodings:** files in UTF-16 (with its mark) and Windows-1252 are changed and written back in the same
    encoding, mark and line ends included.
  - **Commands:** the time limit is a setting (5, 15, 30 or 60 minutes).
  - **Room for files:** when the context is nearly full, what the answer read first is taken out of view (the
    model is told and can read it again) instead of the answer stopping there.
  - Smaller things: a change ended with Stop is labelled "Not applied (stopped)", not "rejected"; a reply with
    no answer is saved in one step; a stopped answer shows an estimate of the context it used.
- **Models:** the parts of a split model are joined by Locruss itself (`gguf.rs`), part by part, so joining no
  longer needs an engine's tool, a sandbox, or twice the model's size in free space (the largest part plus
  1 GB). The result was compared with llama.cpp's own tool on a 2.5 GB model split in five: identical, byte
  for byte. This also makes split models work on Linux.
- **Attachments** (all read in the sandboxed helper, as before)
  - **Old Office files:** .doc (Locruss's own reader: main text and footnotes, fields as their results, page
    breaks), .xls (the `calamine` library) and .ppt (own reader: the present version of each slide, in order).
    Tried with files written by LibreOffice.
  - **Scanned PDFs are drawn**, with `hayro` (a PDF renderer written in Rust, built without its embedded
    fonts), instead of taking each page's stored picture out. Tried with scans stored as JPEG, JPEG 2000,
    JBIG2, two-dimensional Group 3 fax and strips: all come out right. The older way stays as the fallback.
    Each attempt is its own helper run, because a failure inside the helper ends it.
  - **Choosing a scan's pages:** the first ten are attached; a button on the first one takes other pages
    ("11-20"), ten at a time. The file is read again from where the user picked it.
  - **Pictures inside documents** (.docx, .xlsx, .pptx, OpenDocument): counted when the file is attached, added
    as images with a button. Small ones (under 120 pixels) are left out.
  - **Word pages:** a .docx or .doc that says where its pages end can be sent page by page, like a PDF.
- **Images**
  - **Painting the area to change.** The painter keeps what was painted as a grid of cells; the backend makes
    the mask from the grid, so no picture from the window is ever decoded. The engine starts from the picture
    itself and keeps everything outside the mask (`--init-img`, `--mask`, with the picture as reference too).
    Tried in the app with FLUX.2 [klein] 4B: "replace the banana with a green pear" changed the painted half
    and left the apple beside it untouched.
  - **Up to three pictures in one edit** (the one to change, and two to take things from). Tried: a sheet of
    paper from a second picture was put beside the apple of the first.
- **Web search:** later messages are told which pages an earlier answer read (title and address, at most six)
  and may open them again; their text is still not sent again.
- **Installer:** after an update it tells Windows to reload its icons.
- **Security: control words in outside text.** While re-checking the engine's options for its newer version,
  a test showed that a web page holding a model's own turn marks (`<|im_end|>`, `<|im_start|>system`, an
  instruction) was obeyed: the engine reads those words as real marks wherever they stand. `untrusted::fence`
  now breaks them (a space after the first character) in everything fenced: web pages, search results,
  attached files, project files, file names and command output. Known forms: `<|…|>`, `<｜…｜>`,
  `<start_of_turn>`, `[INST]`, `<<SYS>>`, `<s>`. A project file that really holds such words is shown to the
  model with the space, so a change to exactly those lines will not be found.
- **Linux: a sandbox for the file reader.** With bubblewrap: no network, no other programs in sight, `/usr`
  read-only, the helper's own program file, one work folder, an empty environment, a memory limit, ended with
  Locruss. PDF, Office and image attachments now work on Linux. Tried in Ubuntu under WSL as an ordinary user,
  with the same test files as on Windows; a shell started in the same sandbox saw no home folder, no `/etc`
  but one file, no network and no other process. Split models work there too (joined without any tool).
- **Two independent reviews** of all of the above (attachments and images; coding chats, models and the
  Linux commit): no high finding, 4 medium, 13 low; all fixed but one (a rename that only changes upper and
  lower case was refused on Windows; fixed later the same day, see the entry above). Of note: a tool request written as text is always shown first, even with
  automatic approval (a model may only be repeating a file it read); a move to a name that tools run shows
  what the file holds; a file is only deleted or moved when Locruss could put it back; the parts of a split
  model are kept until the joined file is whole when there is room for both.
- **Intel engine builds measured** on the development PC (Intel Arc built-in GPU, llama.cpp b13623, Qwen3
  30B-A3B, 512 tokens read and 128 written, twice each):

  | Build | Reading (tokens/s) | Writing (tokens/s) | Whole run |
  |---|---|---|---|
  | Vulkan | 1400 | 47.6 | 19 s |
  | SYCL | 494 | 42.5 | 87 s |
  | OpenVINO (it chose the processor) | 67 | 9.5 | 153 s |

  Vulkan stays the recommended build; the other two stay behind "Show advanced options".
- **Looked at and left:** a bundled SearXNG (a server of its own, with Python or Docker to install and keep
  updated: not something Locruss can set up safely with one click) and Mojeek as a second search provider
  without a key (its search API is paid for).
- **Tried:** 132 automated tests pass on Windows, 124 on Linux; the release installer builds. In the Windows
  app with Qwen3-Coder 30B-A3B: a file deleted, another moved into a new folder, both undone (the folder made
  for the move was removed again); a scan's pages chosen and a document's pictures added; a painted edit and
  a two-picture edit. In the Linux app with Qwen2.5-Coder 7B: a command the model wrote as text was shown,
  approved and run; the same model then lost its way in a file change (it repeated itself and changed nothing).

### Linux: a first version that builds and runs (2026-12-22)
*(What this entry lists as missing on Linux — the engines' sandbox, memory limits, self-update — was built
later the same day: see the first entry above.)*

- **Why now:** Linux was moved ahead of MCP tools. Ubuntu 24.04 was installed under WSL on the development PC
  to build and try it; everything below was tried there, as an ordinary user, and nowhere else.
- **What was needed.** Most of the code already compiled for Linux: 22 errors in three files. Added:
  - **Engines:** llama.cpp's and stable-diffusion.cpp's Linux downloads (CPU and Vulkan), `.tar.gz` unpacking
    (nothing outside the folder; a link in the download is written as a copy of the file, so the engine's folder
    never holds links), program marks kept, and only the builds published for the system are offered.
  - **Starting an engine:** no sandbox on Linux yet, so the same question as on Windows is asked first, with its
    own wording. The engine gets a reduced environment, and Linux ends it when Locruss ends (tied to a thread
    that lives as long as the engine, because Linux ties this to the starting thread). Whether the port really
    is the engine's is read from `/proc`.
  - **Commands in coding chats:** found on the PATH under the name asked (what the name leads to is checked
    too), in a session of their own, ended with everything they started on Stop, at the time limit and when
    Locruss closes; lower-case proxy variables; a PATH without folders of the project.
  - **Data folder:** always owner-checked and private to the user (`chmod 700`); network disks recognised from
    the system's list of mounts; Linux system folders refused as projects.
  - **Graphics cards:** read from the system's device list, named from `pci.ids`; memory from the AMD driver or
    `nvidia-smi`.
  - **Window:** dictation and self-update are hidden or refused with the reason; wording that named Windows.
  - **Package:** `tauri.linux.conf.json` builds a `.deb`.
- **Left Windows-only on purpose:** PDF, Office and image attachments, dictation and joining a split model are
  only ever done inside a sandbox, and Linux has none yet.
- **Tried:** 114 automated tests pass on Linux (122 on Windows). In the app: first run, the CPU chat engine and
  the CPU image engine installed from inside it, a model download resumed after an interruption, the question
  answered with Cancel (engine not started) and with yes (remembered), a chat (about 15 tokens/s on the
  processor), the engine ended when Locruss was killed, a project folder linked in a coding chat, the `.deb`
  built, installed and started. The Vulkan engines were downloaded and run, and refused for finding no
  graphics card, which WSL does not have.
- **Not shown by these trials:** a command approved through the window. The small coding model that fits a
  processor-only trial (Qwen2.5-Coder 7B) wrote its tool calls as plain text, so no command was proposed;
  running, stopping and ending commands is covered by the automated tests.
- **Two reviews.** The first found nothing high, two medium (the data folder was not made private inside the
  home folder; what a command had started outlived Locruss closing) and 18 low. The second, of the fixes, found
  nothing high and two medium (all of `/var` and `/run` refused as project folders; a card's memory
  over-estimated from its memory window, now left unknown). All four and most low points were changed. Left:
  a program that leaves a command's group on purpose, and what a command started if Locruss crashes; no memory
  caps; behaviour inside other packaging. The last fixes were not reviewed a third time.

### Coding chats: an answer that claims a change that was not made is sent back (2026-12-22)
- **Seen:** in trials the coding model sometimes wrote "I've renamed the function…" without having changed any
  file. The chat already said "No files were changed by this answer." under such an answer, but the false
  sentence was still the answer.
- **Now:** when the final text of an answer in a project chat says a file was changed, renamed or created
  (first person or "has been …"; English and Portuguese) and no change was applied and no command ran in that
  answer, the text is not shown as the answer. It is kept with the thought process, and the model is told that
  nothing was written: it makes the change (asked for as always), or answers again without the claim. Once an
  answer; if the model repeats it, the "No files were changed" line still says what is true.
- **Limits:** other languages are not recognised (the line under the answer covers them); a sentence that only
  sounds like a claim costs one more step.
- **What does not count as a claim:** code shown in the answer, sentences about the answer itself ("in the
  version below", "an example"), and sentences that say nothing was changed. The note to the model says to change
  a file only if the user asked for that.
- **Two reviews.** The first found nothing high, one medium (ordinary sentences such as "I've added type hints
  in the version below" were taken for claims, and the note pushed the model to change a file nobody asked for)
  and six low; the medium and four low were changed. The second found nothing high and two medium, both changed:
  the fixed line "No file was changed in this answer." could appear under a change applied after the model was
  sent back, and "I've applied the suggested changes" was not taken for a claim. Its low points (a curly
  apostrophe, "Done.", "the changes have been made", Portuguese "não os alterei") were changed too. Left as they
  are: the token count leaves out the held-back text; the check is off once a command has run in the answer; a
  claim worded with "below" or "example" is let through. These last changes were not reviewed a third time.
- **Tried in the app, on the final code:** a forced false "I've renamed the function total to sum_all" was held
  back and the answer said that no changes were made; a real rename of a function in two files was applied and
  reported as before; asked for an example only, the model showed the code and no answer was held back.

### Decided: two text models are not kept loaded (2026-12-22)
- **Looked at:** keeping the chat model and the coding model loaded together, to skip the wait when a coding
  chat follows an ordinary one.
- **On the development PC (64 GB, integrated GPU):** each of the two models (18.6 GB files) needs about 19.5 GB
  at 16K context, so about 39 GB together; about 32 GB was free, about 26 GB after the reserve Locruss keeps for
  Windows. They do not fit together. A switch now takes about 7 s to load with direct loading (it was 12–19 s).
- **Decision:** dropped. It would save about 7 s a switch, only on PCs with memory for two models, and would
  need a second engine process, memory checks for two and a way to choose which to unload. It could not be tried
  on this PC.

### Context: a line when a chat is nearly full, faster loading (2026-12-22)
- **A line when a chat is nearly full.** The engine says how many tokens the model had in view; a count is saved
  with each answer. From 75% of the context size a line above the message box says so ("fills about 80% … 13K
  of 16K tokens"); from 90% it warns that the AI may soon be unable to answer and points to a new chat or a
  larger context size. Answers from before this have no count and show no line.
- **What the count is:** what the next message will start from, that is the conversation as the model read it
  at the start of the answer plus the answer it wrote. Files and web pages the tools brought in during an answer
  are not sent again and are not counted, and neither is the thinking.
- **Faster loading.** The model file is read straight into memory (`--load-mode dio`) when the engine build
  has that option. This is found by looking for the option's own help text in the engine's files (nothing is
  run), so older builds, which stop at a flag they don't know, start as before.
- **Measured (2026-12-22, Qwen3-Coder 30B-A3B, 32K context, Vulkan on an Intel Arc integrated GPU, build
  12977; a prompt of about 6000 tokens, then about 180 tokens written):**

  | | Load | Memory taken | Reading the prompt | Writing |
  |---|---|---|---|---|
  | As before | 12–19 s | 20.2 GB | 1124 tokens/s | 33.7 tokens/s |
  | Direct loading | 7.4 s | 21.0 GB | 1239 tokens/s | 33.8 tokens/s |
  | Compact context memory (not kept, see below) | 12 s | 19.3 GB | 462 tokens/s | 24.3 tokens/s |

  Memory figures are the drop in free memory and move by a few hundred MB between runs.
- **Tried in the app:** the engine started in the sandbox with direct loading; answers saved their counts (136,
  then 181 of 16384); the line appeared at 80% and 95% and not at 50% (fill levels set by hand).
- **Two reviews:** the first found nothing high, one medium (the count included what tools had read, so a short
  project chat could warn at once; changed to the count above) and five low (four changed; one left: after a
  stopped answer, which has no count, the line shows the figure of the answer before it). The second found
  nothing high or medium and two low points about how exact the count was (high with long thinking, low when an
  answer was written over several steps): the answer's part is now worked out from its share of everything
  written.

### Decided: no compact context memory setting (2026-12-22)
- **What it was:** a setting, off by default, that kept the context with 8 bits a value instead of 16
  (`--cache-type-k q8_0 --cache-type-v q8_0`), about 53% of the memory. Built, measured and tried in the app, then
  removed the same day.
- **Why removed:** on the development PC it saved about 1 GB at 32K (of about 20 GB) and cost about 28% of the
  writing speed and more than half of the reading speed (table above). It only helps when one more context size
  would otherwise not fit, and how it behaves on other graphics back ends was not known. One setting less to
  explain.

### Coding coworker, step 3: commands you approve (2026-12-22)
- **What:** in a coding chat with a project folder, the AI can propose a command to run there (`run_command`).
  The chat shows the exact command, the program file that would start and the folder, with **Run**, **Run with
  internet access** and **Don't run**. Asked every time; nothing makes it automatic. The result is a line in the
  answer with the exit code, the time and (opened) the end of what the command wrote.
- **How (`src-tauri/src/commands.rs`):**
  - No shell: the line is split into a program and its arguments; pipes, redirection, `&&`, `;`, backticks and
    variables are refused, and so are shells, script hosts and remote-login programs.
  - A bare name runs only a program from the PC's PATH, never a file of the project; a program of the project
    runs by its path, and the card says so.
  - It runs in the project folder (or a folder inside it), as the user. Git looks no higher than the project
    folder for a repository.
  - The environment is the user's without variables that look like passwords or keys, and nothing can wait for
    input. Unless "with internet" is chosen, proxy settings point nowhere and pip, npm, cargo, Git and others are
    told to work offline.
  - A Windows job ends the command and everything it started after five minutes, on Stop and when Locruss
    closes, and caps their memory. The last 256 KB of output are kept; the chat keeps the last 6000 characters.
  - The output goes to the model as untrusted text. After a command the user did not allow, the answer runs no
    more commands.
- **Not in the sandbox:** see the roadmap's known limits. This replaces the earlier plan ("in the sandbox where
  that works"), which does not work for developer tools without changing permissions on the user's folders.
- **Trial (Qwen3-Coder 30B-A3B, a small Python project with one failing test):** asked to run the tests, the model
  tried pytest (not installed), then three other ways until the tests ran, each shown and approved; it then fixed
  the cause (a change card, approved) and ran them again: 3 tests OK. A declined `git status` was not run and the
  model said so. It did more than asked once (fixed the bug when only asked for the result). Builds, npm and
  cargo were not tried.
- **First review (whole change):** nothing high. Four medium and eleven low, all changed:
  - A shell could be reached under its short Windows name (`POWERS~1`): the program's real name and place are
    now what is checked and shown.
  - Characters that can't be seen, or that turn text around, are refused in a command.
  - A refused command, or one that could not start, was shown and exported as "Ran": it now reads "Did not run"
    with the reason.
  - A harmless-looking command can run a file the AI changed a moment earlier: the card now names the files this
    answer changed, and says when changes are applied without asking in the chat.
  - Smaller: programs a command starts by name are not looked for in the project folder first; Git does not
    start a watcher named in the project's own settings; notes on the card for code given on the command line
    and for git commands that start other programs; more shells and remote tools refused; an argument with a
    quote inside reads as one argument; more kinds of secret variables are held back (and Git's author name is
    not); a command is not run when no room is left for its output; the buttons can't be pressed for half a
    second after the card appears; window-title codes are removed from output; reading the output can't hang
    the answer.
  - Not changed then: the command was started and only then put under the limits (closed afterwards: a
    command is now started paused and let run once it is under them); DLL files of the project can be loaded
    by a program run there, which is part of running in a project.
- **Second review (the fixes, and the whole file again):** nothing high. Two medium and fifteen low:
  - A plain folder of the project could be made to look like a Git repository with settings of its own, so
    that `git st` started another program: Git is now told not to accept such folders (tried by hand: the
    planted shortcut ran without the setting and is refused with it), and the card has a note for options that
    point Git elsewhere and for words that are not Git's usual commands.
  - A command that ran left no record when the answer failed afterwards: it is now kept with its output.
  - Smaller: Microsoft Store programs and names like `python3.12` are found again; blank characters that are
    not spaces and wide forms of quotes are refused; a path is shown as the path that is used; the note about
    code on the command line fires less often by mistake and also covers awk, sed and `npx -c`; file names in
    the "this answer changed files" note are quoted, cut short and sorted; the folder argument is checked;
    addresses with a name and password in them are not passed on; trouble after a command started reads
    "ended", not "did not run"; the command stays in view on a tall card and always reads left to right.
  - Not changed, and now in the roadmap's known limits: a project's own `.git` settings can make Git start
    other programs; programs a command starts by name may be looked for in the project folder first.
- **Third review (only the last fixes, and starting a command paused):** nothing high. One medium and six low,
  all changed: `git grep -O<program>` now gets the "can start other programs" note; options that take a value
  can no longer hide a shortcut from that note; `npx`, `npm init` and `npm create` are noted as able to download
  and run a program; an address with only a key before the "@" is not passed on; the programs that open a Linux
  system installed on the PC are refused like other shells; full-width characters are refused with a message
  that says so; a command that could not be let run is reported, not left waiting.
- **Last trial, on the final code (same model, the project now a Git repository):** tests run (pytest missing,
  then unittest: 3 OK after the fix, whose card named the changed file); `git status` ran inside the project
  only; a declined `git log` was not run and the model said so; `cmd /c dir` was refused with the reason. After
  that refusal the model proposed five more commands nobody asked for (`ls -la`, `git diff`…), each needing a
  click.

### Decided: the image model is not kept loaded between images (2026-12-22)
- **Measured** from the log of one picture on this PC (Z-Image Turbo, Vulkan, integrated graphics): about 115 s in
  all, of which loading the three model files about 3 s, reading the description about 3 s, drawing (8 steps)
  about 84 s and decoding about 25 s. The first step took about 7 s longer than the others (probably warm-up).
- **So** keeping the model loaded would save roughly 3 to 10 s of 115, while holding about 6 GB of memory and
  needing `sd-server` (a program that stays running and listens, unlike `sd-cli`, which makes one image and
  exits). Removed from the roadmap, with the security note that belonged to it.

### Coding coworker, step 2: changes you approve (2026-12-22)
- **What:** in a coding chat with a project folder, the AI can propose a change to a file or a new file. The chat
  shows it as a card (removed lines red, added lines green) with **Apply**, **Apply, and don't ask again in this
  chat** and **Reject**. Nothing is written before Apply. Applied changes have **Undo**, an answer with several has
  **Undo all**, and a line sums up what the answer changed. *Changes: ask me first* in the line above the message
  box switches automatic approval for that chat (asks for confirmation, and is off again when Locruss is closed).
- **How:** two tools for the model, `edit_file` (replace one piece of text, which must be found exactly once) and
  `create_file` (`src-tauri/src/changes.rs`). The file's own line endings are kept. Before a file is changed, a copy
  is saved in the chat's folder in Locruss's data (deleted with the chat); Undo only goes ahead if the file still
  holds exactly what the change wrote.
- **Limits kept:** only inside the project folder (checked on the real location, and again at the moment of
  writing), never inside `.git`, `.ssh` and similar, never files that usually hold passwords or keys, never over an
  existing file when creating. Files or folders whose name starts with a dot (tool settings) are always shown
  first, also with automatic approval. No deleting, renaming or running anything.
- **After a rejection** the answer makes no more changes: in the first trial the model proposed the rejected
  change again and then others nobody asked for.
- **Trial (Qwen3-Coder 30B-A3B, 16K context, a two-file Python project):** fix a crash on an empty list (applied,
  correct), create a test file (applied, correct), rename a function (rejected: one question, file untouched),
  add a function and its test with automatic approval (two files changed, correct), Undo and Undo all (files
  back exactly as before). Larger projects and longer changes were not tried.
- **Review (one reviewer, the whole change):** no high finding: no way found to write outside the project folder,
  to have one answer approve another question, or to switch automatic approval on without the user. Fixed, two
  medium: changes applied before an answer failed kept no card (they are now saved with the "No answer" reply);
  a card could hide what was approved (lines are shown up to 2000 characters and the card says when it is cut,
  a change to the last line break is said in words). Fixed, small: the record is saved before the file is
  touched and the file is put back if writing fails; automatic approval ends when the chat's folder changes;
  undo only works in the folder the change was made in; folders for a new file are made one level at a time;
  the approval state is read per chat; a change without its record still shows as a line; Undo all goes on
  after one failure; the whole path is shown when approving, invisible characters are marked on cards and not
  accepted in new names; the export names changes.
- **Second review (one reviewer, the fixes and `changes.rs` again):** no high or medium finding; all eleven fixes
  hold. Fixed, small: a carriage return by itself in the model's text is dropped (it did not show on the card);
  line and paragraph separators are marked on cards and not accepted in new names; long lines wrap on the card
  instead of running off to the side; a new file that could not be written whole is removed, and a failed write
  or undo puts the file back (if that fails too, the message says where the copy from before is); a new file
  never makes a deleted project folder again; the line under the message box no longer shows a stale "applied
  automatically"; a chat that changed project files counts as having read them (web search stays off). Recorded,
  not fixed: the "No answer" reply is saved in two steps; a change ended with Stop is recorded as rejected. These
  fixes were not reviewed again.
- **Last trial on the final code:** fix, new file and Undo correct again. Asked to rename a function, the model
  made no change at all and still wrote that it had renamed it. The instructions now forbid that, and an answer
  in a project chat that changed nothing says "No files were changed by this answer." under it.

### Dictation: speech to text (2026-12-16)
- **What:** a 🎤 button in the chat. Click, speak, click again: the text is put in the message box (not sent).
  Set up once in Setup → AI engines → Speech engine (engine 9 MB, Base model 148 MB or Small 488 MB).
- **How:** whisper.cpp's `whisper-cli.exe` (MIT), from its GitHub releases with the published fingerprint, as a third
  engine kind. Models from whisper.cpp's own Hugging Face repository at a fixed revision, checked against fingerprints
  kept in the code. The window records with the browser's recorder, converts to plain 16 kHz samples and hands only
  those over; Locruss writes the sound file itself, so the engine never parses a file from elsewhere.
- **Security and privacy decisions:** the speech engine runs only in the Windows sandbox (no fallback outside it:
  it needs no graphics card, so there is no reason for one); the recording lives in a work folder that is deleted
  when the text is back and at the next start if Locruss crashed; two minutes at most; language codes and sizes
  are checked before anything runs. The browser's own speech recognition was rejected: it sends the voice online.
- **Tried:** a sentence spoken by Windows' offline voice (6 s) came back word for word in about 1 s with the Base
  model, through the sandbox. The button was tried with the browser's stand-in microphone (a test tone), which
  correctly gave "Nothing was heard". The real microphone and Windows' permission question were not exercised.
- **Also:** a download whose connection is cut before anything arrives is retried twice (seen on a network that
  resets some connections).
- **Microphone permission:** the window asks once whether the page may use the microphone and remembers the answer.
  *Forget microphone permission* (Setup → Speech engine) resets it through the window component's own interface;
  a block is forgotten at once, so the next click on 🎤 asks again. Windows lists these accesses under
  "Microsoft Edge WebView2", the component Locruss's window is drawn with. New dependencies in name only:
  `webview2-com` and `windows-core`, both already part of Tauri.
- **Review (one independent reviewer, 2026-12-16):** no high finding; argument handling, the sandbox use and the
  engine-kind guards were found correct. Fixed: a second click while the microphone question was open could leave
  the microphone on; a recording stopped by the two-minute limit was refused as too long; making an image deleted a
  running dictation's work folder; the engine's text file is now read only if it is a real file and only its
  beginning; the recording's folder is deleted on every way out (a failure to delete is reported); "Delete
  everything" stops a running dictation; the speech engine is not updated or removed mid-dictation; *Forget* and
  *Remove dictation* discard a running recording instead of writing it out; clearer messages for a busy microphone
  or a closed question.
- **Second review (2026-12-16):** no high finding. Fixed: the engine was run once outside the sandbox with `--help`
  as its install test, against what the documents said: the speech engine is now not run at install at all (its
  first use, in the sandbox, is its test); a block is forgotten automatically once only, then the Windows switch
  is named; leaving the chat page or opening another chat ends a recording and discards it; dictation can't start
  while a question about the model is open; clearing the images folder waits for a running dictation; an empty
  recording gets the "too short" message; Forget/Remove also cancel a recording that is still being asked about;
  the work folder's deletion is tried once, and counts as done only when the whole folder is gone. These fixes
  compile and the automated tests pass, but no automated test covers them and they were not reviewed again.
- **Known:** the Speech card offers no engine update button (the update check and command already cover the speech
  engine; only the button is missing). *Remove dictation* and setting it up again gets the newest engine.

### Whole-app review (2026-12-16)
One independent reviewer read everything except the dictation code. No high finding; `paths.rs`, `sandbox.rs`,
the web fetch rules, the local relay's key check, the project-folder limits, the window's HTML handling and the
release workflow were read in full and found sound.
- **Fixed:**
  - Sandboxed programs (both engines, the model joiner, the speech engine) now get only the environment variables
    Windows programs and graphics drivers need, not the user's whole environment: tokens and keys other tools keep
    there are out of reach of a model file that took an engine over.
  - A web search is at most 200 characters.
  - A model file name with an accented letter in a particular place closed the app when it was added.
  - The local relay to the chat engine handles at most 64 connections at once and no longer closes the app if a
    thread can't be made.
  - An engine is not removed while it is being installed or a model is being downloaded or added; a model is not
    deleted while it is downloading.
  - The name of a file or path in the sentence that introduces untrusted content is cleaned and shortened.
- **Recorded in the roadmap, not done:** approval before each web search; asking before a user-added model runs
  without the sandbox; where the record of an engine's files is kept; two timing cases (the carry-over's Continue,
  Delete everything).
- These fixes were not reviewed again.

### Decided after the review (2026-12-22)
- **Each web search is approved first.** With 🌐 Web on, the model's search is shown (the exact words) with
  *Search*, *Search, and don't ask again in this chat* (kept until Locruss is closed) and *Don't search*. Nothing is
  sent before the answer; Stop counts as no. Pages need no question of their own: they can only be opened from the
  results of an approved search or from a link the user wrote.
- **No engine runs without the sandbox unless the user agreed.** Where an engine can't be started in the sandbox,
  a dialog says what the sandbox is, why it could not be used (usually the graphics driver) and what running
  without it means, and asks once. The answer is a setting; *Ask me again* in Setup takes it back. This path can't
  be reached on the development PC (the sandbox works there), so the dialog itself was not seen.
- **Update button for the speech engine** in its Setup card, filled by *Check for engine updates*.
- **Review of these three (one reviewer):** no way found to reach a search without the question, or to turn the
  sandbox permission on from the window. Fixed: the question could be wiped by the next repaint (two searches in
  one step), leaving the answer waiting; the keyboard is no longer moved to *Search*; invisible characters are
  removed from a search, so what is shown is what is sent. Tried in the app before these last fixes: a real
  dictation, *Don't search* and *Search*.
- **Two timing cases from the whole-app review, fixed:** while *Continue* or *Go back to Lychnos* is at work,
  nothing else can start (a message, a download, a model), and the step only starts when nothing else is running,
  so nothing can be written under the name being left. *Delete everything* waits for running work to end, tries
  again for a few seconds if a file is still open, and deletes chats last, so stopping part-way no longer loses
  them. Neither was tried for real: the first needs an installed Lychnos, the second deletes all data.
- **Review of those two fixes (one reviewer):** no high finding. Fixed: attaching files took no part in the new
  rule, so files dropped during the step could still be written under the old name (attaching and the renaming
  now keep each other out); moving the data folder and *Delete everything* are refused during the step; the
  message shown meanwhile says the folder is being renamed, whichever way.
- **And a last review of those (one reviewer):** no high or medium finding. Fixed: moving the data folder now
  holds its own place for its whole length; clearing the models or engines folder is not refused because a file
  is being attached; the message names attachments too. Tried in the app afterwards: two pictures pasted at the
  same moment and a text file through the Windows dialog were attached and removed again.
- **Not changed, by decision:** the record of an engine's files stays in the engine's folder (listed with the
  residual risks in the roadmap).

## 0.2.0 (2026-12-15)

### Renamed to Locruss (2026-12-15)

The app was called Lychnos up to 0.1.3. Entries below use the new name throughout; where they say "Locruss"
before this date, the app was Lychnos at the time.

- **Name and icon:** Locruss ("Local Rust Harness"; "Harnust" was a working name for a few hours, never released); the icon is an atom with a gear at its centre: grey in the dark theme, black in the light
  one, and grey on a dark tile as the app icon.
  Program name, installer, app identifier (`com.locruss.app`), data folder (`LocrussData`), its mark (`.locruss`)
  and the settings folder all use the new name.
- **Themes:** Settings → Preferences → Theme offers Gray (the default), Dark and Light, with the colours of the
  author's website (Gray = its default theme in dark mode, Light = the same in light mode, Dark = its "Black"
  theme). The app no longer follows the Windows light/dark setting. The choice is kept in `settings.json` and by
  the window (`ui/theme.js` applies it before the page is drawn). The logo is grey on Gray and Dark, black on Light.
- **Own top bar:** the Windows title bar is hidden (`decorations: false`); the app's header is the bar, in the
  theme's colours, with its own minimise / maximise / close buttons. Dragging and double-click-to-maximise are
  Tauri's own (`data-tauri-drag-region`); a drag strip covers the welcome screen and open dialogs. The window gets
  four window permissions for this (start dragging, toggle maximise, minimise, close) and nothing else.
  Known limit: Windows 11's snap-layout menu does not appear when hovering the maximise button (Win+arrows and
  dragging to a screen edge are Windows' own and unaffected).
- **Carrying an install over** (`rebrand.rs`): Locruss finds Lychnos's data through Lychnos's own note of where it
  is, and works from a folder that still has the old name and mark. A dialog at start ("Lychnos is now Locruss")
  offers Continue / Not now / Go back to Lychnos. Continue removes the Lychnos program with its own uninstaller in
  passive mode (every released Lychnos uninstaller keeps data in that mode), renames the data folder and its mark,
  and removes Lychnos's note, window cache and sandbox profiles. Each step reports on its own and can be retried.
- **Never merged, copied or deleted:** if a folder with the new name already exists next to the data, or a file is
  held open, the rename is refused and everything stays as it was (tests cover both).
- **Going back:** the dialog and Settings → Updates offer it. The data folder gets its old name and mark again,
  Lychnos's note is rewritten, Locruss removes itself, and the Lychnos 0.1.3 download page is opened when Lychnos
  is no longer installed.
- **Review of the carry-over (one independent reviewer):** no high finding; three medium, fixed. The data folder
  is renamed only after Lychnos is removed (Lychnos would otherwise start on an empty folder); once the folder is
  renamed, Locruss's note and state point at it before anything else can fail; going back writes Lychnos's note
  first and corrects it if the rename fails. Also: the old uninstaller is only run from a folder nobody else could
  write to, `rebrand_leave` only acts after a go-back, and only the old file reader's own sandbox profiles are
  removed. These fixes were tested but not reviewed again.
- **Second review (whole uncommitted change):** one high finding, fixed: arriving as an update, the installer made
  no shortcuts (it skips them in update mode), so removing Lychnos would have left no way to open the app. The
  installer hook now creates a Start menu shortcut, and a desktop one if Lychnos had one. Also fixed: going back
  restores Lychnos's note exactly when the rename fails; a failed note after the rename puts the folder's name
  back; "Delete all data and uninstall" refuses a folder still under Lychnos's name; choosing an existing
  `LychnosData` folder no longer nests a new one inside it; the Lychnos uninstaller is only run from inside the
  user's profile; the saved theme is applied at start; two colours unreadable in the Light theme. The installer
  was built with the new hook but not run. These fixes were tested but not reviewed again.
- **Run for real (2026-12-15)** on a PC with Lychnos 0.1.2 installed and its data: the installer run the way
  the updater runs it created the Start menu and desktop shortcuts and left Lychnos alone; **Continue** removed
  Lychnos and its shortcuts, renamed the folder and mark, and removed the leftover settings; every chat file was
  byte-identical afterwards and all models had the same names and sizes; **Go back to Lychnos** restored the
  names and Lychnos's note and removed Locruss; a reinstalled Lychnos 0.1.2 found the data and opened the chat
  with its images. Two things changed because of it: Continue now waits by itself while the AI is still loading
  (at start it usually is), and the installer's shortcut step looks for the Lychnos program file, because
  Lychnos's uninstaller leaves its registry entry behind.
- **Third review (the fixes above only):** one medium finding, fixed: the question asked by *Go back to Lychnos*
  inside the dialog was drawn underneath the dialog, so the button looked dead; it is now on top, and Continue
  and Go back can no longer run at the same time. Two low ones, fixed: when the new place could not be recorded
  and the name could not be put back, Locruss now works from where the data is; and at start, a note naming a
  folder that is gone is followed to the same data under the app's other name next to it, so a rename cut short
  never ends in an empty new folder.
- **Uninstalling Locruss** only ever offers to delete a data folder carrying Locruss's own mark, so data that
  Lychnos may still be using is never offered.

### Whole-app review (2026-12-15)
One independent reviewer read the whole app for privacy leaks, injection, the sandboxes, downloads and data
safety (not reached: the file parsers inside the sandboxed reader, parts of `images.rs`, `hardware.rs`,
`context.rs` and `gguf.rs`, the catalog's contents). No high finding. Fixed:
- **Split models are joined in the sandbox.** `llama-gguf-split --merge` reads the parts with llama.cpp's own
  reader and ran with the user's rights and network; that went against "a model file is never read by engine
  code outside the sandbox". It now runs through `sandbox::start` (reads the engine folder and the parts'
  folder, writes only to a work folder, 8 GB, no network), and there is no join without the sandbox. An import
  of split parts first copies them into `models/<id>.parts`, so the sandbox is never let into a folder of the
  user's. Tried in the app with a small public split model: from a link, and as an import of four parts
  through the file dialog; both joined, verified and left nothing behind.
- **A tool call is only run in a step that offered tools** (see below): with web search off, a call the model
  writes anyway is dropped.
- **A failed answer is recorded in the chat** ("*(No answer: …)*") instead of leaving the user's message with
  nothing after it, which some models refuse in the next message; the window then shows the chat as saved.
- **Smaller:** a character split across two pieces of a streamed answer is no longer damaged; deleting the chat
  that is being answered no longer leaves the window on a deleted chat; opening two chats quickly cannot show
  one under the other's id; exporting a chat with a damaged date no longer ends the app; a folder chosen for a
  new chat is dropped when the first action is an image.
- **Known and left (low):** the same "deleted while being made" case for images; a link's confirmation shows the
  address as written (look-alike letters included); sandboxed programs inherit the user's environment variables
  apart from engine settings (they have no network to send them).

### Coding coworker, step 1: reading a project
- **One button.** `</> Code` makes the chat a coding chat; a line above the message box then shows the model
  that answers and the project folder (*Add project folder*, or the folder's name with a ✕). The line is a row
  of its own, below tips, errors, the Switch question and attached files, so none of them covers it.
- **Which model answers.** A coding chat goes to the coding model chosen in Setup, else to the best coding
  model installed (same rule as the recommendation). Without one the chat model answers and the line offers
  *Get a coding model*. **A project folder needs a coding model** (decided 2026-12-15): in the trial the general
  model twice concluded "this is not in the project" after looking in the wrong place. In a project chat the
  "keep the loaded model" question is not asked.
- **Tools** (`project.rs`): `list_files`, `read_file` (numbered lines, in parts), `search_files` (plain text, not
  case-sensitive). Results are fenced as untrusted text. No web tools in a project chat.
- **Limits.**
  - Paths are relative, without `..`, drive letters or device names; the real path (links resolved) must be
    inside the project folder, and a search never follows links.
  - Never read: files that usually hold passwords or keys (`.env`, `*.pem`, `*.key`, `id_rsa`, `.npmrc`,
    `credentials.json`, `secrets.*` and similar), binary files, files over 2 MB.
  - Not accepted as a project folder: a whole drive, a network folder, a link, Windows and program folders, the
    user's profile and its personal folders as such (Documents, Desktop, Downloads…), anything under AppData,
    and Locruss's own data or program folder. The folder is checked again at every message.
  - A search stops after 60 lines, 6,000 files or 12 seconds; one result is at most 8,000 characters, and the
    total per answer follows the context size.
- **Against guessing** (found in the trial: the model answered without looking, invented names and then repeated
  itself): the first step of an answer must be a tool call; an answer written without looking is set aside as
  thought process and the model is sent back to look, once; text written before a tool call is not part of the
  answer; one step is at most 2,500 tokens; up to 14 steps per answer.
- **Independent review (2026-12-15):** no way was found for the model's text to read outside the project folder
  or to reach the web in a project chat. Fixed from it:
  - a project chat is never handed to the model for reading images (a new picture is refused unless the coding
    model can see);
  - a search now also ends after 60,000 entries or 12 seconds when the project is mostly folders or skipped files;
  - a chat that has read a project keeps web search off after the folder is removed, since its answers quote
    the files;
  - not accepted as a project: personal folders wherever Windows or OneDrive keeps them, settings folders of
    other programs in the profile (anything inside a folder there whose name starts with a dot: `.ssh`, `.aws`, `.config`…), and folders inside `.git`, `.ssh`, `.aws`,
    `.azure`, `.gnupg`, `.kube` or `.docker`; nothing inside such folders is listed, read or searched
    (`.git/config` can hold a token);
  - more files of keys are never read (`credentials`, `.envrc`, Terraform state and variables, `.ppk`, `.ovpn`,
    `known_hosts`, `client_secret*`, `service-account*` and others);
  - the folder must still be the one chosen (not another reached through a link put in its path); turning
    coding off always removes the folder; an answer written in the same step as one more look is kept; a file
    is read with a limit of its own; the window ignores a folder chosen while another chat was opened.
- **Second review, of those fixes (2026-12-15):** no high finding. Fixed: a tool call is only run in a step
  that offered tools (so a chat with web off, or one that read a project, cannot search even if the model writes
  the call); an unknown tool is saved under a fixed kind; the model is told when web cannot be turned on in a
  chat; a private key under any file name is not read (`-----BEGIN … PRIVATE KEY-----`); example files such as
  `.env.example`, and source files named like `service_account.py`, are readable again; one very large folder is
  not read whole.
- **Known and left (low):** file names reach the model outside the fence (one line, no line breaks); Stop takes
  effect after a running search ends (12 seconds at most); in a cloud-synced project a search opens online-only
  files, which makes the sync program download them; a folder chosen for a new chat stays remembered until the
  next new chat when the first message fails; a message sent in the instant a folder is being linked can be
  answered by the chat model once.
- **Trial (2026-12-15, six questions on a copy of this code, 16K context):** with Qwen3-Coder 30B-A3B: looked
  first 6 of 6, nothing invented, no repetition; 3 fully right, 1 with a wrong detail, 2 incomplete and saying so.
  With the general Qwen3 30B-A3B: 3 right, 1 with a wrong detail, 2 wrong conclusions.

## 0.1.3 (2026-12-09 to 2026-12-14)
- **Scrolling up while an answer is being written works** (bug in 0.1.2 and before): any scroll that stayed within
  60 px of the bottom counted as "at the bottom", and every scroll up starts there, so a fast answer pulled the
  view back down. Now moving up at all stops the following (the scroll position, and directly the wheel, a swipe,
  the Up / Page Up / Home keys, the scroll bar); it resumes at the bottom or with the ↓ button.
- **Guide tab** beside Chat / Setup / Settings, replacing the help panel in the chat: how data is treated, why
  there is a text engine and an image engine, how models and ratings work, how to use the app. The **?** button in
  the chat bar was removed. Its text is static (in `index.html`).
- **Messages from Locruss in the top right corner** (`toast` → `#notices`), no longer over the conversation: each
  has a close button, errors stay until closed, others go after 5 seconds, at most four are shown, a repeated
  message replaces itself. Text only (`textContent`).
- **The top bar shows everything that is running:** while an image is made it names the image model, and when
  the chat model stays loaded beside it, both ("2 models running: … · …"; the full sentence in the tooltip).
- **Tips and errors about the message bar** (a button turned on, attached files, a message that could not be
  sent) show as a line right above the message box, in the interface's colours, with a close button (`hint`);
  outside the Chat tab they become corner messages.
- **Wording:** "The AI is stopped" is now "No model currently running" (top bar and the card over the message
  box; button "Start the model"). In Setup, the third step "Ready to chat" is green once an engine and a model
  are installed, and says whether a model is running (before, it stayed "to do" whenever the model was stopped).
- **Import a model file from this PC** (Setup → Models → "Add a model file from this PC"): a `.gguf` file chosen
  in a Windows dialog shown by the backend is copied into the data folder, checked to be a model the engine can
  describe, fingerprinted (so Verify works) and added to the list as "Added by you". A model split into several
  files is joined into one with `llama-gguf-split`, which ships with the chat engine (run with the engines' env
  scrub, no window, cancellable). Tested: unit tests for names/IDs/parts, and the tool splitting and re-joining
  an 18.5 GB model; the dialog flow itself was not driven in the app (done on 2026-12-14, see below).
- **Excel (.xlsx) and PowerPoint (.pptx) attachments**, read by the same sandboxed helper as PDF and Word, with
  no new dependency: sheets as tab-separated rows (formula results, dates written as dates, numbers as Excel
  shows them), slides as text. Tested with files saved by Excel and PowerPoint themselves, also through the
  sandboxed helper.
- **DuckDuckGo blocks:** searches are spaced 2.5 s apart, and after a block Locruss sends it nothing for five
  minutes and says how long is left; the model is told not to search again in that answer. Still no fallback to
  another provider.
- **Found while testing:** on a PC with security software that redirects some connections, the sandboxed helper
  could connect to three public DNS services on port 443, and nothing else. Specific to such PCs; tracked in the
  roadmap's security follow-ups. Not caused by these changes (the sandbox code is unchanged since 0.1.1). The
  developer probe (`probe`, test builds only) now also writes which addresses connect.
- **From the review of these changes** (one independent reviewer, 2026-12-09; no high finding, two medium, both
  in the import and fixed): a model imported from a file can no longer reach the download path (it has no
  repository, so "Download" could have asked Hugging Face for an empty repository name; now refused in the
  backend and not offered in Setup); the joining tool is tied to Locruss's lifetime like the engines. Low ones
  fixed: the data folder can't be switched during an import; the Excel reader stops at its output limit inside a
  sheet, keeps Excel's own limits per cell and per row, shows dates before March 1900 correctly, leaves
  durations (`[h]:mm`) and very small numbers as stored, and says when a sheet or slide could not be read.
  Left: failures of the joining tool all get the same message (its own error text is not captured); sheet names
  and slide order follow file numbering, which matches files saved by Office. (The joining tool's message was
  changed on 2026-12-14, see below.)
- **Smaller:** unfinished imports (`local-….gguf.part`) are removed at start; experimental engine builds are
  hidden until "Show advanced options" is clicked under "Other builds" / "All builds".
- **A second model that edits images:** FLUX.2 [klein] 4B (smaller), the same model in a 2.5 GB file (Q4_0, from
  the same pinned repository, Apache-2.0) instead of 4.3 GB. It needs less memory, so a 16 GB PC without a
  graphics card gets a model recommended for editing (before: none). Tried in the real app (create 63 s, edit 129 s at 1024×1024 on built-in
  graphics): the engine peaked at 12.8 GB while editing, under the 15.5 GB it is rated with. The figures for the
  small picture size were first estimated from the file-size difference (measured on 2026-12-14, see below). Quality order for recommendations: Z-Image Turbo, FLUX.2 klein, its smaller file,
  Stable Diffusion 1.5.
- **More small fixes:** the "can't see images" message is said once per set of attached pictures, not again on
  every chat switch; files attached while an image was being prepared are kept when that image fails to start;
  work folders left by an image cut short are removed before the next image, not only at the next start; the
  ✏️ Edit button also shows with keyboard focus and on touch screens; the Switch / Keep question takes keyboard
  focus and gives it back to the message box.
- **Not changed, by design:** the same model can get a different demand rating on built-in graphics than on a
  graphics card of its own, because built-in graphics uses the PC's normal memory. The rule that is tested is
  that a better PC is never rated worse.
- **Dropped:** the installer test on a clean PC (no such PC available).
- **Four small fixes left over from the reviews:** Enter in the message box no longer stops an answer that is
  being written (only the Stop button does); the ↓ button sits at the bottom of the conversation itself, so it
  can't cover the message box, attached files or a question below it; when the image model in use is deleted, the
  one that takes over is the best one this PC runs (`images::best_installed`), not just the best; the context
  sizes shown in Settings (and Auto) count the vision add-on's memory, as the check at start does.
- **"Use as message"** next to Copy on code blocks in answers: puts the block's text in the message box (after
  what is already there) without sending. Decided against sending in one click: what the AI writes can be shaped
  by a web page it read, and it must only become a message when the user sends it, as with copy and paste.

### More improvements, released in 0.1.3 (2026-12-14)
- **Split models from a Hugging Face link.** A complete set of parts (`-00001-of-0000N`, every part present with a
  published SHA-256, listing pinned to a commit) is offered as one size, marked "In N parts". The parts are
  downloaded to `models/<id>.parts`, each checked against its fingerprint, joined with the engine's
  `llama-gguf-split --merge` (the same code as the import), the result is read as a GGUF and its own SHA-256 is
  stored for "Verify"; then the parts are removed. An interrupted download resumes; parts already complete are
  kept. Needs an engine installed and about twice the size on disk while joining. Tried in the app with a small
  public split model (3 parts, 27 MB): look up, add, download, join, verify, delete. Not tried with a
  multi-gigabyte one.
- **OpenDocument files** (.odt, .ods, .odp) are read by the sandboxed reader from `content.xml`: paragraphs as
  lines, table rows as tab-separated lines, sheet and slide headings, dates as stored. Repeated empty cells and
  hostile repeat counts are bounded like the Excel reader. Checked with files saved by Word, Excel and PowerPoint
  in OpenDocument format; not with files saved by LibreOffice.
- **Scanned PDFs.** When a PDF has no text, the sandboxed reader saves the largest picture of each of the first
  10 pages (JPEG, or 8-bit grey/RGB pixels) as an image attachment "name · page k of n", re-encoded like any
  image, and tells the user. It stops at the first page it can't convert, so the pictures are always pages 1 to
  N. Fax-style encodings (CCITT, JBIG2) and JPEG 2000 are not converted and give the old message. Checked with
  PDFs built by the tests, including through the real sandbox; not with a PDF from a real scanner.
- **Choosing pages of a PDF.** The helper now writes a PDF's text page by page (only when every page could be
  read; otherwise as one text, as before). The host keeps that copy as `pages.txt` beside `text.txt`; the
  attached file shows a button ("All 4 pages") where the user types pages such as `1-5, 8`. `text.txt` is
  rewritten with only those pages, each under a "--- Page k ---" line, and the model is told which pages it got.
  Tried in the app: a wrong page number is refused with a message, Escape cancels, and with pages 2 and 4 of a
  4-page PDF chosen the model listed only the words on those two pages.
- Not done: web pages that need JavaScript (kept as a known limit, see ROADMAP).
- **Reading an image, checked in the app (2026-12-14):** with Qwen3-VL 8B downloaded and set for "Reading
  images", a pasted picture of an invoice made Locruss switch to it, and it answered with the right invoice
  number and total (13 s). Development build, not the release build.
- **Independent review of these four additions (2026-12-14):** no high finding and no security or privacy
  finding. Fixed: for a PDF with text, nothing else the helper left (page pictures, counts) is kept, so
  `pages.txt` is only ever the host's own copy, and thumbnails have a 2 MB cap; a PDF is extracted once, not
  twice; free disk space is checked before joining the parts of a split model, with its own message; a split
  set no longer shares its ID with a single file of the same name; one row of an OpenDocument sheet has a size
  budget; a form feed in a PDF's text is no longer taken for a page break; page folders of a scan are removed
  if adding them fails. Left as known: part files already in the parts folder are trusted on resume (they were
  verified when downloaded); the scan limits listed in ROADMAP.
- **Second review, of those fixes only (2026-12-14):** no high and no privacy finding. One medium, fixed: the
  new ID of a split model could be longer than the list accepts, so the model was "added" but never shown;
  the ID is short again and adding refuses an ID the list would not accept. Low, fixed: a text of only spaces
  from the helper counts as no text; sizes are added without overflow; a PDF whose pages hold no real text
  still gets the page-picture attempt; the page box returns the keyboard to the message only after Enter or
  Escape. Left as known: sending while a page choice is still being saved sends the earlier choice (fixed the same day, next entry).
- **Six small fixes (2026-12-14), not independently reviewed:**
  - Send waits for a page choice that is still being saved.
  - A scanned page the PDF marks as turned (`/Rotate`, also when inherited) is stored turned.
  - Excel workbooks that count dates from 1904 (old Mac Excel) show the right dates.
  - A failed join of a split model says why when it can tell (disk full, a part missing, can't write). The tool's
    output goes to a file that is read and removed; only fixed sentences are shown.
  - **Engine updates:** Setup → "Check for engine updates" asks GitHub, only when pressed, and offers "Update to
    …" per engine; updating stops the engine first. Tried in the app with a spare build.
  - **Engine files are re-checked:** installing records the size and SHA-256 of every engine file in
    `engine.json`; before an engine is first run in a session every recorded file must be unchanged and no
    program or library may have been added. Tried in the app: a planted `version.dll` made the start refuse,
    and without it the engine started. The record sits in the engine's own folder, so this catches damage and
    planted files, not someone who can also rewrite the record. Engines installed earlier have no record.
  - Found while testing: an engine install could fail with "Access is denied" when security software was still
    checking the unpacked files; the install now waits up to 20 s and retries.
  - Measured on the processor-only image engine: FLUX.2 [klein] 4B (smaller) at 512 px peaked at 4.45 GB to
    create (rated 4.5) and 5.05 GB to edit (rated 7), so its small-size figures hold.
- **Windows file dialog, checked in the app (2026-12-14):** a PDF attached through the real "Open" dialog and
  a small model file imported through it (copied, fingerprinted, "Verify" passed, then deleted). Dropping a
  file on the window is not covered by any automated check.
- **Image engine in the Windows sandbox (2026-12-14).** The image engine now runs in an AppContainer with no
  capabilities (no network, by Windows), a memory cap and a single process, reading only its own folder, the
  image model's folder and its work folder. Before the first image of a session Locruss asks the engine to list
  its graphics devices inside the sandbox and outside; only if both lists match is the sandbox used, otherwise
  the engine runs as before (the log's first line says which).
  - Checked in the app on this PC (Intel graphics, Vulkan): a create (Z-Image Turbo), an edit (FLUX.2 [klein]
    4B, 137 s, in line with earlier edits) and a Stop part-way all worked with the sandbox on. No outside address
    was contacted to test it. Not tried: other graphics cards, the CUDA and processor-only builds.
- **Third review of the day (engine update and small fixes), 2026-12-14:** no high and no security or privacy
  finding. Two medium, fixed: an engine update could leave no engine installed if the old one was in use or the
  new one could not be moved into place; the installed engine is now moved aside, only deleted once the new one
  is complete, and put back on any failure, and an update is refused while a model is being downloaded or
  imported. Low ones fixed: the join log is always removed and only its end is read; a failed engine test
  removes the unpacked copy; the update offer stays after a failed update; Send is cancelled when a page choice
  is refused; `/Rotate` given as 90.0 or by reference; rotation after downscaling; `date1904='1'` and prefixed
  workbooks. Left: the engine file check runs once per session and shows no progress on very large builds.
- **Review of the image engine sandbox (2026-12-14):** no high finding. Medium ones, fixed: after an engine
  update or a model downloaded again in the same session the sandbox was lost (or images failed) until restart,
  because the read permission was only given once per session, so it is now given before every run; the check
  that the engine works in the sandbox could wait for ever on an engine that hangs, so it now has a working 30 s
  limit; one failed check switched the sandbox off for the whole session, so only a success is remembered; an
  engine update interrupted between its two moves could lose the engine, so the record is now written before
  the swap, the swap is one move, and an engine left aside is put back at the next start. Low ones fixed: Stop
  waits until the engine is gone before its work folder is removed; reading the engine's output ends when the
  engine has; permission is never given through a link. (Both loose ends were closed the same day, see below.) Re-checked in the app after the
  fixes: engine install, refusal of a planted file, update, and an image created, edited and stopped.
- **Fax-style scans (2026-12-14):** scanned PDFs whose pages are stored in the black-and-white fax encoding
  (CCITT Group 4, and one-dimensional Group 3) are now converted to page images, inside the sandboxed reader,
  with the `fax` library (MIT, no dependencies). Checked with a page encoded by the test itself, not with a
  file from a real scanner. JBIG2 stays unread.
- **Pages that need JavaScript (2026-12-14):** a page that carries scripts and comes back with almost no text
  is now reported to the AI as "builds its content with JavaScript, which Locruss does not run", so it uses
  another result. No site code is run. Covered by a test of the rule, not tried on a live site.
- **Two loose ends of the image engine sandbox (2026-12-14):** Setup now says, under the image engine, whether
  the last image was made with Windows' network block on (or why not); and sandbox profiles left behind by a run
  that crashed are removed at the next start.
- **Last pass over the known limits (2026-12-14, after the commit above):** everything in the notes that was a
  fix or a check doable on this PC.
  - Engines installed by an earlier version get their files recorded at first use, so the check before running
    applies to them from then on.
  - Resuming a split model download checks the parts already on disk again before using them.
  - Excel and PowerPoint: sheets and slides follow the document's own order and names (its relationship list),
    not the file numbering, so files written by other programs than Office come out in the right order.
  - The clean-up of leftover sandbox profiles had never found any: Windows stores the profile name in lower
    case. Found by a new test that leaves a profile behind on purpose; fixed.
- **Release build checked on this PC (2026-12-14):** built locally (installer included, without the update
  signature) and run: Word, Excel, PowerPoint, OpenDocument, a scanned PDF, a JPEG and a four-page PDF attached
  through the real "Open" dialog and read by the sandboxed helper; then an image created with the engine in
  the sandbox and stored. All correct, no page errors. Not covered: the in-app update to this version, which
  only a published release can show, and dropping a file on the window.
- **The two pending security items, applied (2026-12-14).**
  - **Chat engine in the Windows sandbox.** Like the image engine, the chat engine now runs in an AppContainer
    with no capabilities where it sees the same graphics devices as outside. A sandbox without network also
    blocks a local port, so the engine listens on a socket file in its own work folder and Locruss holds the
    port on 127.0.0.1 itself, passing each connection on unchanged (the engine still asks for the key). Checked
    in the app: answers, Stop part-way, an answer after that, stop and start of the engine, an image made while
    the chat model was loaded; the engine process had no listening port, and none was left running after
    Locruss was killed. Setup shows whether it is on. Otherwise the engine starts as before.
  - **File reader in a stricter sandbox.** The helper now runs as a "less privileged AppContainer" when it
    starts there (checked once per session; otherwise the ordinary sandbox as before). Shown locally, with
    nothing sent: in the ordinary sandbox the helper could make UDP and TCP sockets (Windows then blocks their
    connections); in the strict one Windows' network library does not start at all (error 10107), and all the
    real test files are still read. Not shown: the network device underneath could still be opened directly,
    so this narrows the gap found on 2026-12-09 without proving it closed.
  - **Review of both (2026-12-14):** no high and no security or privacy finding. Fixed from it: an engine that
    starts in the sandbox but does not get as far as answering was started once more the ordinary way (taken
    out again the same day, see the last review below); the sandboxed engine may read its own files and the model's
    files only, not the whole models folder; each Locruss window has its own socket folder; Stop no longer
    waits on a thread the app needs. Left: a failed sandbox check is repeated at each start.
  - **Release build, final code:** chat (answer, Stop part-way, engine stop and start), the real test files
    through the file dialog and an image, all with both sandboxes on; the engine process listened on no port.
  - **Path limit of the chat engine's sandbox, removed (2026-12-14):** a trial showed socket files work in
    folders with letters outside plain English ones (the address is UTF-8), so that restriction is gone; when
    the data folder's path is too long for the address (100 bytes), the socket file goes into a folder of its
    own in the user's temporary folder. The file reader's sandbox item was taken off the roadmap: what is left
    of it cannot be shown on this PC without the outside-address test.
  - **Last review before the push (2026-12-14),** of the parts not yet reviewed. One security finding, fixed:
    the retry outside the sandbox defeated it, because a model file made to crash the sandboxed engine would
    then have been loaded with the user's own rights. There is no automatic retry any more: when the engine
    fails after starting in the sandbox, the error is shown. The sandbox is only skipped when the check before
    the start (same graphics devices inside as outside) fails, which no model file takes part in. Low ones
    fixed: the socket folder is made new by the start itself and is never a link; it is removed when a start
    fails, and folders left in the temporary folder by windows no longer running are removed at start; a
    document's own list of sheets or slides is followed only when it names all of them; an older engine whose
    files cannot be read for the record is refused. Nothing to withhold was found in what is published.
  - **Review of that last commit (2026-12-14).** One finding, fixed: the engine was still started outside
    the sandbox whenever the sandbox could not be set up, and a model file that took the sandboxed engine over
    might have arranged that for the next start (by locking its own work folder). Now: once an engine has run
    in the sandbox since Locruss was opened, it is never started outside it (an error is shown instead); every
    start gets a new work folder; and a sandboxed program can no longer change who may use its work folder.
    The engine starts outside the sandbox only when the sandbox cannot be used before any model has run in it
    in that session (the device check fails, the paths are too long, or Windows refuses to set it up). Low
    ones fixed: leftover socket folders are removed only for windows no longer running, a shorter message for
    an older engine that cannot be read, and its check runs once per session.
  - **Review of the engines' sandbox as a whole (2026-12-14).** No way was found to force a start outside
    the sandbox on demand; four weaker points were found and closed. (1) The "never outside the sandbox again"
    rule only lasted while Locruss was open, and the image engine had none: it is now a note in the engine's
    own folder (`sandbox.ok`, which a sandboxed engine can read but not write), written once the engine has
    worked in the sandbox, and it holds for both engines until the engine is installed again or updated. (2) A
    socket folder left by an earlier window with the same process number made the next start skip the sandbox:
    the next free name is used, and a window's own leftovers are removed at start. (3) The relay passed any
    local connection on to the engine: now only a connection whose first request carries the key, or the
    keyless health check when it does not come from a web page, so a page in a browser cannot talk to an
    engine that a model file has taken over. (4) After a refused start Setup no longer says the engine was
    started without the block.
  - **Check of those fixes (2026-12-14):** three of the four confirmed closed. Tightened: the keyless health
    check is passed on only when addressed to `127.0.0.1:<port>` itself, because a browser does not mark a
    request as its own when the page uses a name that merely points to this PC; and the note that an engine
    has run in the sandbox is written when it is started there, before the model is read, not when it is ready.
- **Documentation pass (2026-12-14):** README, ROADMAP, RELEASING, the notices and the Guide were checked line
  by line against the code and brought up to date.

## 0.1.2: editing images, demand ratings, fewer model switches (2026-12-06)
- **Editing images** with the same image engine (stable-diffusion.cpp `--ref-image`), no new engine. New catalog model
  **FLUX.2 [klein] 4B** (Apache-2.0, ungated; Q8_0 diffusion model + Qwen3-4B text encoder + FLUX.2 VAE, all pinned
  by revision and SHA-256): one model that creates and edits, 4 steps. FLUX.2 klein 9B was not used (non-commercial
  license, gated); Z-Image has no edit model the engine supports. With 🎨 Image on, attaching one picture (or ✏️ Edit
  on a picture in the chat) makes the message an edit; the new picture keeps the original's shape. New role
  **Editing images** (`edit_model`; unset = automatic: the image model if it can edit, else the best downloaded
  model that can, `images::editing_model`). Models that can't edit say so.
  Measured 2026-12-06 with sd-cli master-1202-825c96f on a built-in GPU (64 GB PC): creating 1024×1024 ~11.5–12 GB,
  ~50–60 s; editing 1024×1024 ~16.3 GB, 96 s (297 s when the PC was short of memory); at 512 px 4.7 GB (create) and
  7.5 GB (edit). Editing has its own memory figures (`edit_need_gb`), used by the memory check and the ratings. A
  1280×960 picture edited at 1024×768 needed less (11.3 GB), so the engine appears to scale the picture to the
  output size; the square edit is the worst case.
- **Privacy of edited pictures:** only images already stored in the chat (re-saved by the sandboxed helper) are used;
  the engine gets a size-capped copy, read without following links, in its per-run work folder (deleted after, and at
  every start); its size is read from the PNG header (no decoding in the main process). The engine opens no port
  and gets only the files Locruss passes it. The chat model never sees edit requests' pictures.
- **Image engine and the network (checked 2026-12-06):** `sd-cli.exe` (master-1202-825c96f) links the Windows
  socket library and contains an optional model downloader and remote offloading (`--mode`/`--script`/`--autodl`,
  `--rpc-servers`; it can read `HF_TOKEN` and proxy variables). None of it runs without those options. Locruss
  builds the option list in one place (`images::engine_args`) and a test (`only_known_options_reach_the_engine`)
  allows only the known options and fails if any of the online ones appear. Both engines are now started through
  `server::keep_engine_private`, which also drops `HF_*` / `HUGGING_FACE*` tokens and proxy variables from their
  environment (before: only `LLAMA_*` / `GGML_*` / `SD_*`); the start-up check of an engine (`--list-devices`)
  uses the same list. The LoRA and embedding folders point at an always-empty
  folder. Watching the engine's sockets during a create and an edit, alone and inside the app: no TCP or UDP
  endpoints. Not yet enforced by Windows (roadmap, section 4).
- **Demand ratings replace "fits / tight / too big":** Low, Medium, High demand, Not recommended. Recommendations pick
  the best-quality model with low or medium demand (high only if nothing else runs). Before, a model had to fit
  entirely in the graphics card, so on a 12 GB card with 32 GB RAM Stable Diffusion 1.5 was recommended over
  Z-Image Turbo, which runs easily there partly in normal memory. Image models and MoE text models (`moe` in the
  catalog, or "-A3B"/MoE/gpt-oss/Mixtral in a Hugging Face name) are rated as splitting well between the card and
  RAM; dense text models are not. For image models split that way, all their files must also fit in RAM (as the
  memory check before each image already required). Hugging Face sizes: the largest quality (Q8/Q6/Q5) when it's
  low demand, otherwise the usual balanced size. Fixed on the way: the MoE detection pattern for Hugging Face names
  contained a stray control character, so it never matched.
- **A small graphics card is never rated worse than none:** a model shared between a card and normal memory gets
  the better of two ratings, "shared with the card" and "all on the processor" (the part on the card only helps).
  A test compares the same PC with and without a card.
- **Licenses checked 2026-12-06** (Hugging Face API): FLUX.2-klein-4B, its GGUF conversion, the Qwen3-4B text
  encoder and the FLUX.2 VAE repository are all Apache-2.0 and ungated; the model card encourages (does not require)
  content filters for the 4B model. THIRD_PARTY_NOTICES names the model, the trademark and the user's responsibility.
- **Fewer model switches:** when the loaded model could answer but another is set for the task, Locruss asks
  "Switch / Keep" (remembered per chat); a necessary switch (an image for a model that can't see) stays automatic.
  The chat model stays loaded during image creation when both fit in the graphics card's memory.
- **Chat:** the view no longer jumps while an answer arrives (it follows only when already at the bottom; a ↓
  button returns there); a **?** next to the bar explains its buttons; error messages sit higher, clear of the
  message box.

### Second independent review before committing (2026-12-06)
Two read-only reviews (backend; UI and docs): no high-severity findings. Fixed:
- **Context sizes were judged by the model's speed** (a side effect of the demand ratings): on a processor-only
  PC an ordinary model above ~9 GB got the smallest context on Auto, and above ~16 GB its sizes were greyed out as
  "too big" with plenty of memory free. Context sizes are now judged by memory only (`models::memory_fit`), plus
  one rule: an ordinary model that fits in the graphics card is not pushed out of it by Auto (`context::fit_at`).
- **Two built-in models could never be downloaded** (already in 0.1.1): `qwen2.5-coder-7b` / `-14b` had a dot in their
  ID, which the ID check refuses ("Unknown model."). Renamed to `qwen2-5-coder-…`; a test now checks every
  built-in ID.
- **Chat events reached the window with the wrong field name** (`chat_id` instead of `chatId`; already in 0.1.1): while
  an answer or image was being made the window lost track of the chat, so after Stop or an error the next message
  went to a new chat and ✏️ Edit did nothing. Fixed with `rename_all_fields` on `ChatEvent`.
- **Keeping the chat model loaded on a built-in GPU** now also requires both models to fit in half of the PC's
  memory (what a built-in GPU can use), not only in the memory free at that moment.
- **Switch / Keep question:** the message and the bar's buttons can't be changed while the question is open, and
  if a file is pasted or dropped meanwhile the message is not sent (before, the text and files from before the
  question were sent). An answer given in a new chat
  that was never sent no longer applies to the next new chat.
- **Scrolling:** opening "Thought process" or a sources list at the bottom no longer jumps to the end; pictures
  keep their size when a chat is drawn again, so a reader scrolled up keeps their place.
- **Locruss's own requests to its engine on 127.0.0.1 never use a proxy** set on the PC (`local_http`, `no_proxy`):
  before, with `HTTP_PROXY` set and no `NO_PROXY`, chat requests could be sent through that proxy.
- README colour legend corrected; wording of "too big" where it can also mean "very slow".
Left as they are (low): the ↓ button, help panel and messages can overlap a tall message box with many attached
files; a few ratings still differ between a built-in GPU and a card with its own memory for the same model; the
image engine reads the picture to edit outside the sandbox (it is the sandboxed helper's re-saved copy, and the
engine is memory-capped).

### Third independent review, of the commit (2026-12-06)
Two more read-only reviews of commit `33b938d`: no high-severity findings; none of medium severity in the UI and
docs; three in the ratings and the image memory plan. Fixed in a follow-up commit:
- **An image was refused where a smaller one would have worked:** when the full size had to be split between the
  graphics card and normal memory and the model's files didn't fit in the free normal memory, `images::plan`
  stopped instead of trying the small size (which may fit in the card alone). It now tries each size in turn.
- **"Never rated worse than without a graphics card" had a gap:** a model using 80 to 95% of the card was "medium"
  where the same PC without a card said "low" (and a bigger card could give a worse rating). The comparison now
  covers that case too; tests check several model sizes and card sizes.
- **Limits for "too big" were tighter than in 0.1.1** on PCs without a graphics card of their own (65% of the
  memory, before 80% on the processor and 70% on a built-in GPU): a 21 GB model on a 32 GB PC became "not
  recommended" and some context sizes were greyed out, although they start. The 0.1.1 limits are back (low up to
  35%, medium up to 60% / 50%, high up to 80% / 70%).
- Also: image models' license link was always empty (the catalog field was not read; a test now checks every
  image model has one); on a processor-only PC an image model is no longer recommended when its small size needs
  more than half of the memory (it would be refused every time); deleting the model used for creating images
  hands the task to another downloaded one; a higher-quality Hugging Face file is only suggested for an ordinary
  model if it still fits in the graphics card; ✏️ Edit sits on wide pictures instead of beside them; a file pasted
  or dropped while the Switch / Keep question is open stops the send instead of being sent along.
- **Sweep tests for the ratings** (after three reviews each found something in them): instead of a few examples,
  tests now check the rules over many simulated PCs (memory 4 to 128 GB; no card, built-in GPU, cards of 2 to
  48 GB; model sizes up to 70 GB; the context sweep without built-in GPUs): a bigger model is never rated better,
  more memory or a bigger card never rates worse, a card is never worse than none, mixture-of-experts is never
  worse than ordinary, Auto context is a comfortable size whenever one exists, and an image model that is not
  "too big" passes the memory check with the memory a PC usually has free. The image sweep found two more cases, fixed: a PC that only makes the smaller picture
  size comfortably is "medium" at best (it was "low", better than a PC with more memory making the full size),
  and image ratings now call the memory check itself (`images::fit_for` → `plan`), so the two can't disagree.
- **Final review** (one reviewer, only the changes made after `33b938d`; agreed beforehand to be the last one
  unless it found a high-severity or security problem): no high, security or medium findings; six low ones.
  Applied: the Hugging Face suggestion also prefers a file that stays in the graphics card in its fallbacks, a
  clearer note for image models rated at the smaller size, the right message when a pasted file is still being
  read. Not applied: when the image model is deleted, its replacement is chosen by quality only, not by what this
  PC runs (rare: several image models on a PC with little memory; choose another in Setup).
Left as they are (low): the context size shown as Auto in Settings doesn't count a vision add-on's memory (the
check at start does); if Locruss is killed while making an image, the work folder with the copy of the picture
stays until the next start (it is cleared at every start); scrolling up by a few pixels while a fast answer
streams can be pulled back to the bottom (as in 0.1.1).

## 0.1.1 interface changes (2026-12-06)
- Chat bar: one box with the message on top and Attach / Code / Image (+ shape) / Web as on-off buttons below;
  on = coloured, the text doesn't change; Stop is a red button.
- Setup, in this order: **Models for each task** (a tile per task), **AI engines** (Text and Image panels side by
  side; builds that aren't installed folded under "Other builds"), **Models** (a card per model, coloured by what it
  is best at, with filters; image models in the same list). One colour per task everywhere (chat purple, coding
  orange, reading images green, creating images pink).
- Coding chats (`</> Code`) also get extra instructions for the model (`CODING_PROMPT` in `chats.rs`): complete
  code in fenced blocks, say which file a change goes in, ask for missing context instead of guessing. The model
  still has no access to the user's files (that is the coding coworker, in the roadmap).

## 0.1.1 pre-release review (2026-12-06)
Independent read-only review of image creation, model roles, the engine-start race fix and the new UI: no
high-severity issues. Fixed:
- Graphics card too small for the image model (`--offload-to-cpu`): the model's files must also fit in the free
  normal memory, or the image is refused up front (before, it could fail only after loading).
- `<lora:…>` tags are removed from image descriptions, and the engine's LoRA folder is the empty work folder, so
  only the model files Locruss chose are ever loaded.
- Starting the chat model (Start, changing the chat model or engine) now holds the same "one at a time" lock as
  answers and images, so a chat model can't load while an image is planned against the same free memory.
  Changing the model during an answer no longer restarts the engine; the next message loads the right model.
- While an answer or image is being made, deleting chats, models, engines or data folders is refused. A created
  image is added to the chat as saved at that moment (a rename or Code toggle made meanwhile is kept).
- Only the current engine start records its port and key (an older, slower start can't overwrite them).
- Progress markers split between two reads of the engine's output are still found; data folder names in
  Settings say what they hold (created images live with their chat).

Second review (same day, of the whole release and the fixes above): no high-severity issues. Fixed: nested
`<lora:…>` tags (removed until none is left) and an empty embeddings folder for the image engine (`--embd-dir`;
both options verified with a real image); a failed model load, or an engine changed during an answer, is retried
by the next message; changing the data folder is refused while an answer or image is being made; the step count
is read even when it arrives late or cut in half; only the current engine start writes the PID file; "Delete all"
models/engines also clears the task choices; "busy" refusals are shown and mention loading; garbled characters in
a message fixed.


### Memory spike while loading a model on built-in GPUs — measured, not reproduced (2026-12-06)
- **Seen:** 2026-12-04, loading Qwen3 30B-A3B (18.6 GB) with the Vulkan build on an Intel Arc Pro B390 (integrated, 64 GB RAM).
  The PC ran critically low on memory during load; after loading, the engine used ~19 GB and 16 GB was free.
- **Hypothesis:** with an integrated GPU, the model briefly exists twice in RAM (memory-mapped file + GPU copy).
- **Measured 2026-12-06** (same PC and model, llama.cpp build 12977; free memory sampled every 0.3 s during load):

  | Load mode | Context | Peak drop in free RAM | After load | Load time |
  |---|---|---|---|---|
  | default (mmap) | 8K | 21.6–21.8 GB | 18.4–21.7 GB | 12–16 s |
  | `--load-mode none` (no mmap) | 8K | 22.2 GB | 18.4 GB | 18 s |
  | `--load-mode dio` (direct I/O) | 8K | 18.7 GB | 18.6 GB | 9 s |
  | default (mmap) | 40K | 21.0 GB | 20.7 GB | 12 s |
  | `--load-mode dio` | 40K | 21.5 GB | 21.3 GB | 10 s |

  No double copy: peak ≈ steady state in every mode (at most ~3 GB extra, which is Windows' file cache and is
  released on demand). The 2026-12-04 incident was most likely other programs' memory plus a large context, with an
  older engine build. **No change made:** this llama.cpp build no longer has `--no-mmap` (replaced by
  `--load-mode`), and passing the new flag would break older engine builds. `dio` loads fastest; revisit making it
  the default once engine-version detection exists.
- Still in place: the engine only starts when the model + context fit in the memory free at that moment
  (see "Context size safety").

### Context size safety — ✅ done (2026-12-04)
- The model file's header is read (`gguf.rs`) to compute the memory each context size needs
  (`context.rs`: model + KV cache + buffers, including sliding-window models like Gemma 3 / gpt-oss).
- Settings: **Auto** (default; largest size up to 32K that fits comfortably), sizes that don't fit are
  disabled, tight ones are marked and need confirmation; never above the model's trained maximum.
- At start: free RAM is measured; the context is lowered automatically if needed (the status says so), and
  the engine refuses to start with a clear message if even 4K won't fit. One chat slot (`--parallel 1`).
- **Possible next steps:** estimate for discrete GPUs using *free* VRAM (DXGI `QueryVideoMemoryInfo`) instead of
  total; a quantized KV cache option (`--cache-type-k q8_0`) to halve its memory; warn during a chat when the
  conversation approaches the context limit.

### Security hardening
- ✅ Downloads verified against the SHA-256 the source publishes (Hugging Face `lfs.oid`, GitHub asset
  `digest`); mismatches are deleted. Nothing to maintain: the fingerprints come from the sources.
  ✅ (0.1.1) **Verify** button per downloaded model (Setup) re-checks the file against its pinned fingerprint;
  a damaged or changed file is deleted and can be downloaded again.
- ✅ The engine requires a random per-session access key (`LLAMA_API_KEY`, passed via the environment), so other
  programs on the PC and web pages in the browser can't use it. Verified: requests without it get HTTP 401.
- ✅ App updates are signature-verified (updater key).
- ✅ Independent security review (2026-12-04) fixed: page reader only reaches public addresses (checked on the
  resolved IP and on every redirect, no proxy, 3 MB cap); `read_page` limited to URLs from search results or the
  user's own messages (prevents exfiltrating the chat via crafted URLs); IDs from the UI validated (no path
  traversal); stricter Markdown sanitizing + CSP (`form-action`, `base-uri`, `object-src`, `frame-src`) + a
  navigation guard; downloads fail closed without a published fingerprint; data folder marked with `.locruss`
  and never deleted from unless marked; leftover-engine cleanup only kills our own engine exe; GGUF header
  sanity limits; unique custom model IDs; single-instance app; CI actions pinned to commit SHAs.
- ✅ Second independent review (2026-12-04) fixed: DuckDuckGo/SearXNG "!bang" redirect leak (searches never
  follow redirects; bangs removed from queries); IPv4-in-IPv6 forms; UI `data-*` attributes stripped from
  answers and app buttons ignore clicks inside answers; URL fragments dropped from page reads; folder links
  (junctions) never emptied through, in the app and the uninstaller; first-run preview never writes settings or
  deletes; pointer files written in a safe order; CI checkout without persisted credentials, `--locked` tests,
  and a `release` environment requiring approval; RELEASING.md no longer overclaims what the update key protects.
- ✅ Prompt-injection hardening (inspired by moodle-obsidian-mcp's sanitizer): hidden HTML and invisible Unicode
  removed before the model reads web text; web text fenced with unguessable markers ("spotlighting"); remote
  media stripped from answers.
- ✅ Dependency audit: `zip` upgraded (6 RustSec advisories, none reachable from Locruss's use); `chrono`
  replaced by `jiff`. Remaining "unmaintained" notices are transitive (Tauri; zbus/zvariant are Linux-only).
- ✅ Third independent review (2026-12-04) fixed: crash on deeply nested pages (depth limit + fast "nesting bomb"
  cut, parsing off the async threads); uninstaller deletion moved into the app (`locruss.exe --remove-data`,
  never follows links at any depth; also removes the WebView2 cache); data folders outside the user profile
  restricted to the user (icacls), network folders refused; "choose No when upgrading" in the uninstall question;
  engine always located inside its own folder; `LLAMA_*`/`GGML_*` environment variables not passed to the engine,
  `--no-webui`; deleted chats no longer reappear. Hardening: data folder only from the folder dialog or default;
  SearXNG URL validated; native confirmation for "Delete all" / "Delete everything"; links in AI answers confirmed
  with the full address; DOMPurify HTML-only profile; tool calls capped per turn and Stop honoured between them;
  built-in and user-added models pinned to an exact revision + SHA-256; free-disk-space check and stall timeout
  for downloads; fsync before atomic renames; GGUF header limits and saturating math; no build cache in the
  signing job; the `release` environment limited to `v*` tags.
- ✅ Fourth review (2026-12-04) fixed: the nesting pre-scan now follows the browser's rules (unmatched end tags,
  raw-text elements, comments, optional end tags, `/>` only in SVG/MathML), is strictly linear, caps start tags,
  and page processing has a 10 s hard limit; data folders outside the profile must be owned by this user, are
  locked on every start (whole access list replaced via SetNamedSecurityInfoW), and engine files must be owned by
  this user; percent-decoding can't panic; unique temp names for atomic writes; in-app uninstall passes
  `/DELETEAPPDATA`; native dialogs attached to the window; README claims narrowed.
- ✅ Fifth review (2026-12-04): pages are now parsed piece by piece with a hard budget (200k elements, 2 s),
  so no page structure can make parsing slow or memory-hungry (the pre-scan stays as a first filter, with the
  browser's comment rules); only the outermost <main>/<article> sections are extracted; profile check uses real
  (canonical) paths; aligned token buffer; failed atomic writes leave no temp files.
- ✅ (0.1.1, shared PCs) When the data folder is outside the user profile, every file and folder of the engine is
  checked for its owner before starting (links inside refused, never followed), and so is the model file; the
  engine's own file search no longer follows links.
- ✅ (0.1.1) Before the session key is sent, Locruss checks that the program listening on the engine's port is the
  engine it started (Windows TCP table, owner process id), and again before every request to it (each step of an
  answer); `/health` is polled without the key. A watchdog reports
  when the engine stops on its own after "Ready" (crash, out of memory, ended from Task Manager).
- Residual risks (documented, no simple fix): engine downloads trust llama.cpp's GitHub releases (the fingerprint
  comes from the same place); a malicious model file is the strongest remaining route for user-added models;
  `latest.json` itself is unsigned (someone with repo write access could point "latest" at an older signed
  release: delete releases with known vulnerabilities); Windows/WebView2 crash dumps follow Windows' diagnostic
  settings; web pages can detect that an engine is running on localhost (but can't use it).
- Remaining low-priority: build unsigned and sign in a separate CI step (so dependency build scripts never see
  the signing key); optionally re-verify the engine files at start (today: keep the data folder where only you can
  write).

### Release / distribution
- ✅ Cloud build: `.github/workflows/release.yml` builds the installer on GitHub's Windows runners when a
  version tag is pushed, so developer PCs don't need Rust, Build Tools or the Windows SDK to release.
- Test the installer on a clean PC (also one without WebView2, e.g. an older Windows 10).
- Windows may keep showing an old icon for pinned/desktop shortcuts after an update (icon cache).
- ✅ In-app updates (Settings → Updates): Tauri updater + GitHub Releases, signature-verified, optional
  check at start-up (off by default). Repository set, key in the `release` environment, v0.1.0 published
  (2026-12-04) and verified ("You have the latest version"). **Still to test:** a real update (v0.1.0 → v0.1.1)
  installed from inside the app.
- ✅ Uninstall asks whether to delete the data (handled by `locruss.exe --remove-data`).
- Code signing (otherwise Windows SmartScreen warns on first run).
- Update check for engine builds (today: remove and reinstall the engine in Setup to get the latest llama.cpp).

### Web search follow-ups
- **DuckDuckGo limits:** Locruss reads DuckDuckGo's no-key HTML page. DuckDuckGo publishes no limits for it, but
  many searches in a short time from one connection trigger a temporary "human check" (seen during testing after
  dozens of searches in a few minutes). Normal personal use is generally fine; heavy use can be blocked for a
  while, and the page could change or be blocked at any time since it isn't an official API.
  Brave Search (official API, free monthly quota) and SearXNG (own server) are the alternatives today.
- ✅ **Reliability (0.1.1):** searches are reused for 10 minutes (fewer requests, fewer blocks); when DuckDuckGo
  blocks, the chat shows a clear reason and the model is told to say the search failed. **No automatic fallback**
  (decided 2026-12-06): searches only go to the provider the user chose, and a saved Brave key is only used when
  Brave is the chosen provider. A second no-key provider (e.g. Mojeek) only if its terms allow this use.
  Still open: consider bundling an easy SearXNG option.
- Pages that need JavaScript to show content return little text.
- ✅ Accuracy: the model is told to open at least one source before stating specifics and to say when it only
  saw snippets.
- Past turns' web results are not resent to the model in later messages (only the final answers are), to save context.

### Model roles: specialised models per kind of task — built 2026-12-06
- Setup → "Models for each task": a model per role, each with its own "Best for this PC" recommendation
  (catalog `coding_score` / `vision_score`, [GPU, CPU]) and the usual fit indicator:
  - **Chat**: ordinary chats (`settings.model`).
  - **Coding**: chats with "</> Code" turned on (a per-chat flag, `chat.coding`). Unset = the chat model.
    Catalog: Qwen2.5-Coder 7B / 14B and Qwen3-Coder 30B-A3B (pinned), plus gpt-oss 20B.
  - **Reading images**: chats with images. Unset = the chat model if it can see images.
  - **Creating images**: messages sent with "🎨 Image" on (phase 3).
- Before each message Locruss picks the model (`model_for` in `lib.rs`): images (new or earlier in the chat) →
  the image model; coding chat → the coding model; otherwise the chat model. If another model is loaded it is
  switched first (the full start path: same file checks and memory safeguard), and the chat shows
  "Loading … (the chat model)…". New images with no image model are refused with a pointer to Setup (the message
  is given back); earlier images without one are described in words.
- Each model card says what it is **best at** (Chat / Coding / Reading images, from the catalog scores and image
  support), with filter buttons above the list and plain descriptions of what each model is good for.
- Only one model is loaded at a time, so alternating between an image chat and a text chat reloads each time.
- Tested end to end: text chat on Qwen3 30B → image message switched to a vision model, which read the image →
  follow-up stayed on it → new text chat switched back.

### Creating images (phase 3) — built 2026-12-06
- Engine: stable-diffusion.cpp's `sd-cli.exe` (GitHub `leejet/stable-diffusion.cpp`), builds CUDA 12 / Vulkan / CPU /
  ROCm (experimental), installed like llama.cpp: newest release containing the build, SHA-256 from GitHub, tested
  with `--list-devices`. Recommended the same way as the chat engine (`engine::recommend_image`).
- `sd-cli` makes one image and exits: no server, no network port, no key. The description goes in a file
  (`--prompt-file`), not on the command line (which other programs can read). `SD_*`/`GGML_*`/`LLAMA_*` environment
  variables are removed. The process is tied to Locruss's lifetime (job object), Stop kills it.
- Models (`resources/image_models.json`), every file pinned (repository version + SHA-256), each file passed with a
  fixed option (`--model`, `--diffusion-model`, `--vae`, `--llm` only):
  - **Z-Image Turbo** (Apache-2.0): Q4_K diffusion model (leejet) + Qwen3 4B text encoder (unsloth, the same file as
    the Qwen3 4B chat model) + FLUX VAE (Comfy-Org's ungated copy; the black-forest-labs original needs a login).
    8 steps, CFG 1.
  - **Stable Diffusion 1.5** (CreativeML OpenRAIL-M): small, for PCs without a usable GPU. 20 steps, CFG 7, euler_a.
- Chat: "🎨 Image" turns the message into the image's description, with Square / Wide / Tall. The chat model is
  unloaded first (both rarely fit in memory); turning 🎨 Image off loads it again. Progress shows the steps.
- The created PNG is stored like an attached image: re-encoded by the isolated file reader (sandbox), saved in the
  chat's folder, shown large in the chat; click opens it in the PC's viewer. The chat model is told an image was
  created (it never receives the picture), and created images don't count as "a chat with images" for model roles.
- Leftover work folders (`images/work-*`) are removed at start-up.
- Measured on the dev PC (Core Ultra X7 368H, Intel Arc Pro B390 built-in GPU, Vulkan):
  | Model | Backend | Size | Time |
  |---|---|---|---|
  | Z-Image Turbo | Vulkan (built-in GPU) | 1024×1024 | 108–124 s (1024×768: 73 s) |
  | Z-Image Turbo | CPU | 512×512 | 164 s |
  | SD 1.5 | Vulkan | 512×512 | 20 s |
  | SD 1.5 | CPU | 512×512 | 130 s |
  On CPU SD 1.5 is barely faster and much worse, so Z-Image is recommended wherever it fits; SD 1.5 is for PCs
  with little memory.
- Progress: steps are read from either output stream, only between "sampling started" (which gives the step count)
  and "sample completed"; model loading shows bars of the same form and is ignored.
- Only one chat answer or image at a time (`GENERATING` task); Start is refused meanwhile.
- Memory safeguards (like chat models): measured peak use (Z-Image: ~12 GB at 1024 on the built-in GPU, ~7 GB at
  512 on CPU) is in the catalog per size. Before each image, after unloading the chat model, `images::plan` checks
  the memory free now (minus the same reserve for Windows as `context.rs`): full size if it fits, otherwise the
  small size (and the answer says so), otherwise a clear refusal. Graphics cards with too little memory of their own
  get `--offload-to-cpu`. The engine runs in its own Windows job: its own memory is capped at the free RAM (a safety
  net; mapped model files and shared GPU memory aren't counted by Windows here, which is why the check before
  starting is the main protection), and the job ends it on Stop, errors, or Locruss closing or crashing. Setup warns
  when no image model fits this PC, and turning on 🎨 Image warns when the chosen model is tight or too big.
- Fixed while testing (chat engine, older bug): a stop during engine launch could leave an untracked
  `llama-server` running with the model loaded and the status stuck on "Loading". The start now keeps the engine
  and changes the status only while it is still the current start.
- Later: keep the image model loaded between images (`sd-server`, with the same port/key protections as the chat
  engine) if reloading for each image proves too slow; image editing (Qwen-Image-Edit, Flux Kontext).

### Attachments and images (phase 2) — built 2026-12-06
- **Attach** with the 📎 button, by dropping files on the window, or by pasting an image (e.g. a screenshot).
  Up to 10 per message. Supported: text and code files, PDF, Word (.docx), and images (PNG, JPEG, GIF, WebP, BMP).
  Size limits (raised 2026-12-06): images 100 MB, PDF/Word 300 MB, text files 20 MB (the real limit is the model's context, checked when
  sending). Files are copied to the helper in pieces, never loaded whole into the app's memory.
- **Only the processed result is kept**, in the chat's own folder (`chats/<chat>/files/`), so deleting a chat deletes
  its files: images are scaled to at most 1280 px and saved again as PNG (this drops hidden metadata such as a photo's
  GPS location); documents are kept as the text read from them. Clicking an attachment opens it in the PC's viewer.
- **Isolation:** PDF, Word and image files are only opened by a separate helper process (`locruss.exe
  --locruss-worker`), with a 120 s time limit and a 1.5 GB memory limit (Windows job), so a malformed or hostile file
  can't crash or hang the app. ✅ **Sandbox (2026-12-06, `sandbox.rs`):** the helper runs in a Windows AppContainer
  with no capabilities: no network, no access to the user's files (only read/run its own program file and use one
  temporary work folder, deleted afterwards; kept results are fresh copies without sandbox access), low integrity,
  and a job allowing one process. It is created suspended and resumed only once all limits are in place. Tested:
  reading/writing outside its folder, network and starting programs all blocked. **If the sandbox can't be created,
  PDF/Word/image files are refused** (text files still work) — decided 2026-12-06 (safest option). The sandbox's
  Windows profile is removed with the data. Review fixes: a fresh sandbox per file (deleted after), so two helpers
  can't reach each other; results are read without following links, must be plain single-name files, and are
  size-capped; the work folder must be removed or the file is refused; ending a helper waits until it is gone.
  Windows' "no child processes" policy is not used (it breaks a system library's start-up in the sandbox; the job's
  one-process limit already blocks starting programs, verified). The message box notes that attachments are only read, never run, and
  that text in them can try to mislead the AI. Files are recognised by their content, not their name. File paths only come from the
  file dialog or a drop on the window, never from the page.
- **Prompt injection:** document text is fenced as untrusted, like web pages; links inside attachments are never
  added to the pages the AI may open.
- **Vision models:** the model's vision add-on (`mmproj`) is pinned and verified like the model and loaded with it
  (`--mmproj`); its memory is counted at start. Gemma 3 12B and Mistral Small 3.2 gained image support; Qwen3-VL 8B
  and Qwen3-VL 30B-A3B were added. Models added from a Hugging Face link get the repository's add-on automatically.
  Already-downloaded models show **Add image support**. Verified 2026-12-06 with llama.cpp build 12977: a small vision
  model read the text in an image processed by Locruss, sent exactly as the app sends it.
- **Limits and checks:** sending an image to a model that can't see is refused before anything is saved (the
  message and attachments are given back); a message whose attachments would not fit the context is refused with
  advice; scanned PDFs (pictures only) are refused with a hint to attach the pages as images.
- **Not yet:** spreadsheets (.xlsx), presentations (.pptx), OpenDocument; reading scanned PDFs (would need OCR or
  rendering pages as images); choosing which pages of a long PDF to send; images inside documents.
- Review fixes (2026-12-06): file size checked before reading (a dropped video or disk image is never loaded);
  unsent attachments cleared at every start; sending is all-or-nothing for a message's attachments; a missing image
  no longer breaks a chat; stricter BMP detection; the helper may not start other programs and its error output is
  capped.
- Dependency note: the PDF reader (`pdf-extract` → `lopdf`) pulls in `ttf-parser`, flagged "unmaintained" by RustSec
  (no vulnerability); it only runs inside the isolated helper.

### Custom models
- ✅ **Add from a Hugging Face link** (Setup → Model): lists the repo's GGUF files with size, fit and a
  recommended size; license shown; download with checksum verification and GGUF header check; same memory and
  context safeguards. Stored as `models/<id>.gguf` + `models/<id>.json`. Gated repos and obsolete ARM-only
  formats (Q4_0_4_4…) are explained/hidden.
- Not yet: **import a .gguf file** already on the PC; models **split into several files** (`-00001-of-0000N`);
  repositories that need a Hugging Face login (gated); vision projector files (`mmproj`) for image input
  (phase 2).

### Smaller improvements
- ✅ (0.1.1) Search across chats (box above the chat list; titles and messages, with the matching text shown).
- ✅ (0.1.1) Tokens and tokens/second under each answer (from the engine's own timings; not shown for stopped answers).
