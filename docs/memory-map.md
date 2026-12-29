# Memory map

Open a conversation in the Windows app and select **Memory map** in the chat header. The map shows recent messages and saved memories from that conversation. Browsing it leaves your memories unchanged.

## Find an earlier message

1. Type a phrase into **Search the map** to look through older messages. Select **Only memories** to narrow the results to saved memories.
2. Select a result to read the matching passage. If the entry has a source, choose **Open message** to jump to it in the chat.
3. Use **Clear search** to remove the query or **Show latest** to return from history to the live view.

Open **Connections** to see what the lines mean. You can hide links based on shared words if they make the map hard to read. On wider windows, **Show beside chat** keeps the map open alongside the conversation.

## Optional matching by meaning

The map and its word search work without a model. A separate setting lets Anton compare short questions in the main chat with previously answered questions, even when the wording differs. The comparison runs on your computer. Selected excerpts can be sent to your chat service.

1. Use a Windows x64 build of `jarvis-app` with the `semantic-memory` feature enabled.
2. From the repository root, run the [model setup script](../scripts/semantic-memory/prepare.ps1) in PowerShell 7. Choose a new folder for MiniLM and ONNX Runtime.

   ```powershell
   $folder = Join-Path $env:LOCALAPPDATA 'Anton-MiniLM'
   ./scripts/semantic-memory/prepare.ps1 -Folder $folder -Download
   ```

   To check an existing installation, run the same command without `-Download`.
3. In the memory settings, enable project advice, then select **Find earlier answers by meaning**. Choose the folder you prepared and wait for Anton to check the files.

Turn off **Find earlier answers by meaning** to disable matching for this profile. Turning off project advice also pauses matching.
