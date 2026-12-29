# Third-Party Notices and Attribution

This repository contains small, pure-Rust logic adapted from permissively licensed open-source projects.

## rtk-ai/rtk (Apache-2.0)

- **Source:** https://github.com/rtk-ai/rtk (v1.4.0, commit `cc473bb`)
- **Licence:** Apache License, Version 2.0 — full licence text in `LICENSES/Apache-2.0.txt`
- **Upstream `NOTICE` file:** Checked against upstream `rtk-ai/rtk` tag `v1.4.0` (`cc473bb`); no `NOTICE` file exists in the upstream repository.
- **Modifications (Apache-2.0 Section 4(b)):** The Apache-2.0 output-filtering logic from `rtk` was modified and reimplemented in pure Rust in `crates/jarvis-core/src/output_filter.rs` for Jarvis/Anton:
  - Added an explicit off switch (`Prefs.filter_command_output` + `JARVIS_OUTPUT_FILTER=0|off|false`).
  - Scoped to `cargo test`, `cargo build`/`check`/`clippy`, `git status`, `git log`, and the `never_worse` guard with zero external dependencies (`git diff` and `git show` are deliberately left unfiltered).
  - Wired into Jarvis's MCP `git` and `ssh_run` tools while preserving all errors, warnings, and test failures verbatim.
- **Explicitly excluded:** `rtk-engine` and `rtk-proxy` (BUSL-1.1), shell hooks, telemetry, and the SQLite tracking DB are **not** used or ported.

## Klang Pianissimo (CC BY 4.0)

- **Source:** https://huggingface.co/KlangAI/pianissimo-sv-onnx/tree/63730c6021234f26b9bbae9a07a04fec39e7a52e by Klang AI, a Swedish fine-tune of NVIDIA Parakeet TDT 0.6B v3 (CC BY 4.0)
- **Licence:** Creative Commons Attribution 4.0, https://creativecommons.org/licenses/by/4.0/
- **Use:** The model files are downloaded unchanged to the user's computer when Swedish speech to text is first used. They are not part of this repository or the installer.
- **Adapted code:** `crates/jarvis-app/src/voice/boost.rs` and the decoding loop in `engine.rs` follow the phrase boosting script published with the model, which follows NVIDIA NeMo (Apache License, Version 2.0, full text in `LICENSES/Apache-2.0.txt`). Rewritten in Rust.

## Whisper and whisper.cpp (MIT)

For local Whisper transcription, Anton downloads the [whisper.cpp Windows x64 command-line tools](https://github.com/ggml-org/whisper.cpp/releases/tag/b5907) and a [converted model](https://huggingface.co/ggerganov/whisper.cpp/tree/5359861c739e955e79d9a303bcbc70fb988958b1). See the [whisper.cpp licence](https://github.com/ggml-org/whisper.cpp/blob/b5907/LICENSE) and the [OpenAI Whisper licence](https://github.com/openai/whisper/blob/main/LICENSE).

## Optional offline memory search

- [paraphrase-multilingual-MiniLM-L12-v2](https://huggingface.co/sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2/tree/e8f8c211226b894fcb81acc59f3b34ba3efd5f42), published by sentence-transformers under Apache-2.0. The optional Windows helper obtains the unmodified quantized ONNX model and its SentencePiece vocabulary. The model file is named `minilm.onnx` locally. See `LICENSES/Apache-2.0.txt`.

The Windows helper in `scripts/semantic-memory/prepare.ps1` accepts local files or downloads them with `-Download`. The optional `semantic-memory` feature uses `sentencepiece-rs` 0.2.2 (Apache-2.0) to tokenize text.

## Microsoft ONNX Runtime (MIT)

Swedish transcription and optional offline memory search use [ONNX Runtime 1.32.0 for Windows x64](https://github.com/microsoft/onnxruntime/releases/tag/v1.32.0). Both installers keep `LICENSE` and `ThirdPartyNotices.txt` alongside `onnxruntime.dll`. Anton loads the runtime through [ort](https://github.com/pykeio/ort) 2.0.0-rc.15 (MIT OR Apache-2.0).

## tiny-http/tiny-http (MIT OR Apache-2.0)

- **Source:** https://github.com/tiny-http/tiny-http (crates.io `tiny_http` 0.12.0), copied to `vendor/tiny_http`
- **Licence:** MIT or Apache License, Version 2.0. Both texts are in `vendor/tiny_http`.
- **Modifications:** Marked with `Anton:` in the source. The rest of an unread request body is read in small chunks on the connection's own thread before its next request, writes stop after 60 seconds without progress, and a connection closes after a failed response. Benches, examples and integration tests are left out.

## Typefaces

- Cascadia Mono — [license](assets/fonts/LICENSE.txt)
- Manrope — [license](assets/fonts/manrope-OFL.txt)
- Schibsted Grotesk — [license](assets/fonts/OFL-Schibsted.txt)
- Instrument Serif — [license](assets/fonts/instrumentserif-OFL.txt)
