# Finding your way around Anton

Start with the main chat. Anton can hand off a task to a project, keep the team's discussion separate and bring the result back to you.

## Start and chat

Choose **Details** to change the assistant's provider or personal instructions. Open the overview to see active projects and decisions. You can attach files, quote a message or edit your own text. If a team has already read a message, editing it does not undo work that has started.

On Windows, Anton saves your draft locally when you pause typing. Press **Ctrl+K** to search conversations, messages, tasks, project files and saved memories. The search runs on your computer without asking a model.

To ask about something on screen, press **Ctrl+Alt+P** and drag over the area you want to share. Check the preview for private information before sending your question. If another program uses the shortcut, use **Point and ask** beside the message field.

## Project work

Choose a project to open its conversation. The project view contains tasks, agents, a map and the activity log. A milestone can include work from several projects. Read the acceptance criteria and check the evidence. A completed board item may still need testing or deployment.

Use **Night shift** to queue work for later. Anton runs one job at a time and gives each job its own thread. Open a thread to review the files it changed before you merge or discard the changes.

## Accounts and providers

Select the account to use before starting a project. Under **Usage**, compare available providers and inspect reported limits. Share an API key with agents only if they need it for their work. Key values are never needed in bug reports.

## Computer and project memory

Review what Anton has learned, pause heavy jobs, save a restore point or test a trusted project in a separate copy. Keep your own backup of important work.

Open **Memory map** in a conversation to explore recent messages and saved memories. Select an entry to inspect it or return to its source message. The mobile web interface also has a map for the current conversation.

In **From Claude**, open a project and choose which local chats and memories to import from Claude Code or the Claude desktop app. The import leaves your original files in place. When you send a message in an imported conversation, Anton shares the imported context with the selected AI service. Previous approvals do not carry over.

## Voice and connected devices

Hold the voice key while you speak and release it to send. On Windows, choose Swedish and download the local **Klang Pianissimo** model (about 760 MB) to see text appear as you speak. If you select a cloud transcription service, it receives the recording.

Enable remote access on Windows and use the private HTTPS address on your own devices. Treat the pairing link as confidential. Send a test notification from General settings if you want to check Windows notifications.

## Screen test index

The Windows UI tests use fictional projects. Set `JARVIS_SHOTS` to an empty folder to inspect the resulting images. The lists marked “Etiketter” contain static interface labels. The examples also include combined labels, sample values and escaped icon identifiers. All links, accounts and usage values in the fixtures are examples.


<details>
<summary>Welcome and chat</summary>

- Etiketter: `Start`, `Chatt`, `Trådar`, `Anton, startsidan`, `Prata med Anton`, `Memory map`, `Öppna Anton`, `Visa översikt`, `Dölj översikt`, `Huvudchatt`, `Visa tidigare meddelanden`, `Ctrl+K`, `Behöver dig`, `Pågår`, `Klart i dag`, `Bifoga fil`, `Läst`, `Svara`, `Neka`, `Tillåt`, `Stoppa`, `Detaljer`
- Navigation examples · `Gå till chatten`, `Sök i samtal…`
- Screenshots · `00-valkommen.png`, `00-valkommen-liten-mork.png`, `01-hem.png`, `01-hem-mork.png`, `01-anton-detaljer.png`

</details>


<details>
<summary>Project navigation</summary>

- Etiketter: `Samtal`, `Visa andra chattar`, `Dölj andra chattar`, `Vad teamet gör nu`, `Väntar`, `Uppgifter`, `Ny uppgift`, `Flytta till`, `Att göra`, `Granskning`, `Klart`, `Agenter`, `+ Lägg till agent`, `Redigera`, `Avbryt`, `Karta`, `Logg`, `Alla agenter`, `Diagnostik`
- Project controls · `+ Ny uppgift`, `Teamledare`, `Får Anton köra tester i det här projektet?`, `Återställ testbehörighet`
- Sample values · `Till: Lead`, `Skickar meddelande → engine`, `+2 till`, `Mer \u{E136}`, `\u{E036} Försök igen`
- Screenshots · `02-team.png`, `02-team-mork.png`, `02b-team-leadchat.png`, `02c-team-bilaga.png`, `03-uppgifter.png`, `03-milstolpar.png`, `04-agenter.png`, `05-karta.png`, `06-logg.png`

</details>


<details>
<summary>Accounts and providers</summary>

- Etiketter: `Inställningar`, `Motorer`, `Kontrollera igen`, `Logga in…`, `Konton`, `Lägg till konto`, `API-nycklar`, `Lägg till nyckel`, `Namn på nyckel`, `Värde`, `Spara krypterat`, `Flytta från Agent Teams AI`, `Mallar`, `Om Anton`, `Abonnemang och förbrukning`, `Återställd, uppdateras vid nästa tur`
- Account controls · `+ Lägg till konto`, `+ Lägg till nyckel`, `Inte inloggad`, `Anton använder inte kontot förrän du återupptar det.`
- Account order · `När det är slut tar Hemma över.`, `Används först: nästa återställning är inte känd än.`, `Använd tidigare: Codex Studio`
- Usage examples · `74 % kvar`, `Avläst för 2 h 5 min sedan`, `Sparade återställningar · 2`
- Spending examples · `Drar från ditt förbetalda saldo`, `Saldo kvar: Okänt`, `Använt i dag: $0.00 · den här månaden: $6.10`, `Utgiftsgräns: $20.00 per månad`
- Sample values · `Jobb-Max`, `78 % kvar`, `12 % kvar`, `61 % kvar`, `19 % kvar`, `50 % kvar`, `Inga bedömda Go-körningar ännu.`, `Sparsam`, `Smart`, `Max`
- Screenshots · `10-providers.png`, `11-konton.png`, `12-nycklar.png`, `13-flytta.png`, `14-mallar.png`, `15-om.png`, `19b-budget.png`, `19f-forbrukning.png`

</details>


<details>
<summary>Resources and memory</summary>

- Etiketter: `Allmänt`, `Minne`, `Vad Anton har lärt sig`, `Spara projektminne`, `Language`, `Skapa återställningspunkt`, `Testa Rust-kopia`, `Visuell QA av Anton`, `Klistra in`, `Markera allt`, `Testa Windows-notis`
- Settings examples · `Språk`, `Köa nattuppdrag`
- Python checks · `Testa Python-kopia`, `Tillåt automatiska Python-tester i kopia`, `Test Python copy`
- Node.js checks · `Testa Node.js-kopia`, `Tillåt automatiska Node.js-tester i kopia`, `Test Node.js copy`
- Sample values · `Bildflyt och minne`, `Tyst`, `Balanserat`, `Prestanda`, `Pausa allt tungt`, `Återuppta`
- Screenshots · `16-allmant.png`, `16-allmant-mork.png`, `17-minne.png`, `19-dator-mork.png`, `25-uppgift.png`, `26-ny-uppgift.png`, `27-diagnostik.png`

</details>


<details>
<summary>Voice and devices</summary>

- Etiketter: `Röst`, `Kopplingar`, `Läs överlämningar`, `Håll inne och prata`, `Läs upp svar`, `Tillbaka`, `Skicka`
- Sample values · `Tjänster och behörigheter`, `Discord`, `DaVinci Resolve`, `Lokal modell`, `Ladda ner`, `Redo på datorn`, `Klart att koppla telefonen.`, `Anslut Mac och iPhone`, `Kopiera länken`, `https://datorn.tailnet.ts.net`
- Screenshots · `18-rost.png`, `18-rost-lokal.png`, `19-kopplingar.png`, `19c-mobilappen.png`, `19d-kopplingar-hela.png`, `19e-pair-devices.png`

</details>
