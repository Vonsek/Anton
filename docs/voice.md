# Local dictation on Windows

1. Open **Settings → Voice** and turn on **Voice control**. Leave **Voice mode** off for push-to-talk.
2. Under **Speech service**, choose **Local (Whisper, free)**. Local transcription needs no API key.
3. Set **Language** before choosing a **Local model**. For live Swedish text, select Swedish and **Better (Klang Pianissimo, ~760 MB)**. For English or automatic language detection, **Better** uses Whisper Small. The smaller option (~60 MB) uses Whisper Base for all three language settings.
4. While online, select **Download** and wait for **Ready on this computer**. You can then transcribe offline.
5. Open the intended chat and keep Anton in focus. Hold **F9** (the default key), speak and release. **Releasing the key can send the message immediately.** If transcription takes 30 seconds or longer after release, check the draft and send it manually.

Local transcription keeps the recording on your computer. Sent text goes to the chat provider you configured. Choosing OpenAI or Groq for speech sends audio to that service when its key is available.

For spoken responses, enable **Read replies aloud** and choose an installed Windows voice. For hands-free use, **Voice mode** listens continuously and sends when you pause. Turn it off when you finish.
