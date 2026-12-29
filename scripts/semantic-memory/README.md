# Find earlier answers by meaning

Anton can compare short questions in the main chat with earlier questions, even when the wording or language changes. MiniLM runs locally. Selected excerpts can still go to your chat service.

This option requires a Windows x64 build of `jarvis-app` with `--features semantic-memory`. Other builds use keyword search.

## Prepare the model

If you already have a prepared folder, skip to the profile settings below. Otherwise, open PowerShell 7 or later at the repository root. Choose a new folder under an existing local directory outside the repository. Avoid network drives and symbolic links.

```powershell
$folder = Join-Path $env:LOCALAPPDATA 'Anton-MiniLM-v1'
& .\scripts\semantic-memory\prepare.ps1 -Folder $folder -Download
& .\scripts\semantic-memory\prepare.ps1 -Folder $folder
```

The first command after the folder assignment downloads the pinned MiniLM model and vocabulary from Hugging Face and ONNX Runtime from Microsoft. It checks SHA-256 hashes before installing anything in the destination and refuses to overwrite an existing folder. See [Third-party notices](../../THIRD_PARTY.md) for sources and licenses.

The final command runs offline. It verifies all five files in the folder, including the runtime notices.

- `minilm.onnx`
- `sentencepiece.bpe.model`
- `onnxruntime.dll`
- `LICENSE`
- `ThirdPartyNotices.txt`

For an offline installation, replace `-Download` with `-Source $source -Zip $archive`. Set `$source` to the directory containing the first two files and `$archive` to the original `onnxruntime-win-x64-1.32.0.zip`. Use the same pinned versions as [prepare.ps1](prepare.ps1).

## Enable it for one profile

1. Open **Settings → Memory** and make sure project advice is enabled.
2. Turn on **Find earlier answers by meaning** and select the folder containing the model files.
3. Stay on the page until verification finishes. Anton saves the folder for this profile on success. **Cancel** keeps your previous choice.

**On** means a folder is configured. If files are missing, Anton falls back to keyword search. Reconnect the drive and select **Try again**, or use **Choose model folder** to point to a new location.

Turning off project advice pauses comparisons and preserves your folder choice. Turning off **Find earlier answers by meaning** leaves the files on disk. A saved folder or an explicit **Off** takes precedence over the legacy `ANTON_SEMANTIC_DIR` environment variable.
