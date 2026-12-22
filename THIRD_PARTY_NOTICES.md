# Third-party notices

Locruss is built on open-source software. Thank you to their authors.

## Bundled with the app

| Component | Use | License |
|---|---|---|
| [Tauri](https://github.com/tauri-apps/tauri) and its plugins | Desktop app framework | MIT or Apache-2.0 |
| [scraper](https://github.com/rust-scraper/scraper) / html5ever | Reading web pages (finding hidden content) | ISC / MIT or Apache-2.0 |
| [jiff](https://github.com/BurntSushi/jiff) | Dates and times | MIT or Unlicense |
| [image](https://github.com/image-rs/image) | Reading and re-saving attached and created images | MIT or Apache-2.0 |
| [pdf-extract](https://github.com/jrmuizel/pdf-extract) / lopdf | Reading text from attached PDFs | MIT |
| [hayro](https://github.com/LaurenzV/hayro) (built without its embedded fonts) | Drawing the pages of scanned PDFs as pictures | Apache-2.0 or MIT (its two small colour profiles: CC0) |
| [calamine](https://github.com/tafia/calamine), [cfb](https://github.com/mdsteele/rust-cfb), [encoding_rs](https://github.com/hsivonen/encoding_rs) | Reading old Excel files (.xls); opening old Office files (.doc, .xls, .ppt); text in older encodings | MIT; MIT; (Apache-2.0 or MIT) and BSD-3-Clause |
| [fax](https://github.com/pdf-rs/fax) | Decoding black-and-white fax-encoded pages of scanned PDFs | MIT |
| [socket2](https://github.com/rust-lang/socket2) | Connecting to the sandboxed chat engine's socket file | MIT or Apache-2.0 |
| Other Rust crates listed in `src-tauri/Cargo.lock` (tokio, reqwest, serde, regex, zip, tar, flate2, libc, sysinfo, windows, sha2, …) | Backend libraries | Mostly MIT and/or Apache-2.0 |
| [marked](https://github.com/markedjs/marked) 15 (`ui/vendor/marked.js`) | Renders Markdown in chat answers | MIT |
| [DOMPurify](https://github.com/cure53/DOMPurify) 3 (`ui/vendor/purify.min.js`) | Sanitizes rendered answers | Apache-2.0 or MPL-2.0 |

The license header of each bundled UI library is kept at the top of its file.

## Ideas and techniques

- The rules for removing hidden web content and invisible Unicode characters before the AI reads a page
  (`src-tauri/src/untrusted.rs`) are adapted from the sanitizer of
  [moodle-obsidian-mcp](https://github.com/CarlosAndreFerreira/moodle-obsidian-mcp)
  (`moodle_mcp/sanitize.py`), MIT License, Copyright (c) 2026 Carlos André Ferreira.
- Fencing untrusted text with unguessable markers follows the "spotlighting" technique described by
  Microsoft researchers (Hines et al., 2024, *Defending Against Indirect Prompt Injection Attacks With
  Spotlighting*).

## Downloaded by the user at runtime (not distributed with Locruss)

| Component | Source | License |
|---|---|---|
| [llama.cpp](https://github.com/ggml-org/llama.cpp) (`llama-server`, `llama-gguf-split` and their libraries) | Official GitHub releases | MIT |
| [stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp) (`sd-cli` and its libraries) | Official GitHub releases | MIT |
| [whisper.cpp](https://github.com/ggml-org/whisper.cpp) (`whisper-cli` and its libraries; optional, for dictation) | Official GitHub releases | MIT |
| Whisper speech models (base, small) in whisper.cpp's format (optional, for dictation) | [ggerganov/whisper.cpp](https://huggingface.co/ggerganov/whisper.cpp) on Hugging Face | MIT (OpenAI Whisper) |
| AI models (Qwen3, Qwen3-VL, Qwen3-Coder, Qwen2.5-Coder, Gemma 3, gpt-oss, Mistral Small, or any the user adds or imports) | Hugging Face | Each model has its own license, shown in the Setup tab. Notably, Gemma models are under Google's *Gemma Terms of Use*. |
| Image models (Z-Image Turbo, FLUX.2 [klein] 4B, Stable Diffusion 1.5) | Hugging Face | Z-Image Turbo: Apache-2.0. FLUX.2 [klein] 4B by Black Forest Labs: Apache-2.0 (only the 4B model is used; the 9B model has a non-commercial license and is not offered), with its Qwen3-4B text encoder (Alibaba, Apache-2.0) and FLUX.2 VAE (Apache-2.0). Stable Diffusion 1.5: CreativeML OpenRAIL-M (with use restrictions). Shown in the Setup tab. |

Model names are used only to identify the models. FLUX is a trademark of Black Forest Labs; Locruss is not
affiliated with, sponsored or endorsed by Black Forest Labs, Alibaba, Google, OpenAI, Mistral AI, Stability AI or any
other model publisher.

What you create or edit with these models is your responsibility: follow each model's license and the law, and
don't use them to make unlawful content or to alter pictures of real people without their consent.

Web search uses the search provider the user selects (DuckDuckGo by default) and is subject to that
provider's terms.
