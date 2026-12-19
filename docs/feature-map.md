# Finding your way around Anton

Start with the main chat. Anton can hand off a task to a project, keep the team's discussion separate and bring the result back to you.

## Start and chat

Choose **Details** to change the assistant's provider or personal instructions. Open the overview to see active projects and decisions. You can attach files, quote a message or edit your own text. If a team has already read a message, editing it does not undo work that has started.

## Project work

Choose a project to open its conversation. The project view contains tasks, agents, a map and the activity log. A milestone can include work from several projects. Read the acceptance criteria and check the evidence. A completed board item may still need testing or deployment.

## Accounts and providers

Select the account to use before starting a project. Under **Usage**, compare available providers and inspect reported limits. Share an API key with agents only if they need it for their work. Key values are never needed in bug reports.

## Computer and project memory

Review what Anton has learned, pause heavy jobs, save a restore point or test a trusted project in a separate copy. Keep your own backup of important work.

## Database backups

Open **Settings → About → Database backups**. Choose **Restore to a new folder** to copy a saved pre-upgrade database. The **Restored database** view shows task and message counts after checking the new copy. **Open folder** reveals it on this computer. The active database and running teams stay in place.

Keep this folder private. It contains database records such as conversations, project settings and permissions. External project files, attachments and login files live separately. Restoring a database copy does not switch profiles or start a team.

### Reset a test permission

Under **Settings → Usage → Project tools**, a damaged automatic test permission disables that permission. **Reset test permission** (Swedish `Återställ testbehörighet`) removes the saved permission and its pending request for this project. The other conversations remain available. Only allow automatic tests again for a trusted project. Tests run on a copy with your operating system permissions.

## Voice and connected devices

Enable remote access on Windows and use the private HTTPS address on your own devices. Treat the pairing link as confidential. Send a test notification from General settings if you want to check Windows notifications.

## Screen test index

The Windows UI tests use fictional projects. Set `JARVIS_SHOTS` to an empty folder to inspect the resulting images. The entries below contain the exact Swedish interface strings used by the localization tests, including escaped icon identifiers. All links, accounts and usage values in the fixtures are examples.


<details>
<summary>Welcome and chat</summary>

- Etiketter: `Start`, `Chatt`, `Trådar`, `Anton, startsidan`, `Prata med Anton`, `Öppna huvudchatten`, `Öppna Anton`, `Visa översikt`, `Dölj översikt`, `Huvudchatt`, `Visa tidigare meddelanden`, `Sök i samtal`, `Behöver dig`, `Pågår`, `Klart i dag`, `Bifoga fil`, `Läst`, `Svara`, `Neka`, `Tillåt`, `Stoppa`, `Detaljer`
- Screenshots · `00-valkommen.png`, `00-valkommen-liten-mork.png`, `01-hem.png`, `01-hem-mork.png`, `01-anton-detaljer.png`

</details>


<details>
<summary>Project navigation</summary>

- Etiketter: `Samtal`, `Visa andra chattar`, `Dölj andra chattar`, `Vad teamet gör nu`, `Väntar`, `Uppgifter`, `+ Ny uppgift`, `Flytta till`, `Att göra`, `Granskning`, `Klart`, `Agenter`, `+ Lägg till agent`, `Redigera`, `Avbryt`, `Karta`, `Logg`, `Alla agenter`, `Diagnostik`
- Sample values · `Teamledare`, `Skickar meddelande → engine`, `+2 till`, `Mer \u{E136}`, `\u{E036} Försök igen`
- Screenshots · `02-team.png`, `02-team-mork.png`, `02b-team-leadchat.png`, `02c-team-bilaga.png`, `03-uppgifter.png`, `03-milstolpar.png`, `04-agenter.png`, `05-karta.png`, `06-logg.png`

</details>


<details>
<summary>Accounts and providers</summary>

- Etiketter: `Inställningar`, `Motorer`, `Kontrollera igen`, `Logga in…`, `Konton`, `+ Lägg till konto`, `API-nycklar`, `+ Lägg till nyckel`, `Namn på nyckel`, `Värde`, `Spara krypterat`, `Flytta från Agent Teams AI`, `Mallar`, `Om Anton`, `Abonnemang och förbrukning`, `Återställd, uppdateras vid nästa tur`
- Sample values · `Jobb-Max`, `78 % kvar`, `12 % kvar`, `61 % kvar`, `19 % kvar`, `50 % kvar`, `Inga bedömda Go-körningar ännu.`, `Sparsam`, `Smart`, `Max`
- Screenshots · `10-providers.png`, `11-konton.png`, `12-nycklar.png`, `13-flytta.png`, `14-mallar.png`, `15-om.png`, `19b-budget.png`, `19f-forbrukning.png`

</details>


<details>
<summary>Resources and memory</summary>

- Etiketter: `Allmänt`, `Language`, `Språk`, `Minne`, `Vad Anton har lärt sig`, `Spara projektminne`, `Köa nattuppdrag`, `Skapa återställningspunkt`, `Testa Rust-kopia`, `Visuell QA av Anton`, `Klistra in`, `Markera allt`, `Testa Windows-notis`
- **Test Node.js copy** (Swedish **Testa Node.js-kopia**) runs the built-in node:test runner on a temporary copy. Use package.json and JavaScript test files such as test/sum.test.mjs or tests/sum.spec.cjs. It runs no npm scripts and installs no packages. The runner needs file summaries, at least one passing case and a successful full run. Use Node.js 24. A root Cargo or Python manifest takes priority.
- **Allow automatic Node.js tests in a copy** (Swedish **Tillåt automatiska Node.js-tester i kopia**) grants the reviewer permission for that one project and test suite. Only allow trusted code. Test files have your local operating system permissions. A separate verdict is required after a successful test.
- `Test Python copy` (`Testa Python-kopia`) runs standard-library unittest discovery in the copied `tests/` folder. A Python project needs a `pyproject.toml`. Mixed projects with a root Cargo manifest use the locked Rust suite.
- `Allow automatic Python tests in a copy` (`Tillåt automatiska Python-tester i kopia`) and `Allow automatic Rust tests in a copy` are separate choices. Revoke the current choice before switching. Existing grants apply only to Rust. The reviewer still needs a fresh verdict for the tested source.
- Run trusted code only. The copy has the user's operating system permissions. Empty suites and runs with no passing test cannot approve a review.

- Sample values · `Bildflyt och minne`, `Tyst`, `Balanserat`, `Prestanda`, `Pausa allt tungt`, `Återuppta`
- Screenshots · `16-allmant.png`, `16-allmant-mork.png`, `17-minne.png`, `19-dator-mork.png`, `25-uppgift.png`, `26-ny-uppgift.png`, `27-diagnostik.png`

</details>


<details>
<summary>Voice and devices</summary>

- Etiketter: `Röst`, `Kopplingar`, `Läs överlämningar`, `Håll inne och prata`, `Läs upp svar`, `Tillbaka`, `Skicka`
- Sample values · `Tjänster och behörigheter`, `Discord`, `DaVinci Resolve`, `Lokal modell`, `Ladda ner`, `Redo på datorn`, `Klart att koppla telefonen.`, `Anslut Mac och iPhone`, `Kopiera länken`, `https://datorn.tailnet.ts.net`
- Screenshots · `18-rost.png`, `18-rost-lokal.png`, `19-kopplingar.png`, `19c-mobilappen.png`, `19d-kopplingar-hela.png`, `19e-pair-devices.png`

</details>
