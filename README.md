# Anton

En personlig assistent för Windows med en gemensam huvudchatt, projektteam och en mobilvy. Ge Anton ett mål, följ vem som gör vad och se vilka steg som har testats.

<p>
  <img src="docs/images/start.png" width="30%" alt="Start med den animerade glöden och tre exempelprojekt">
  <img src="docs/images/chat.png" width="30%" alt="Ett kort samtal med Anton">
  <img src="docs/images/goals.png" width="30%" alt="Projektets milstolpar med ansvarig och granskningsläge">
</p>

*Mobilwebben med påhittade projekt och testdata. Gränssnittet är på svenska.*

## Kom igång på Windows

1. Hämta den portabla Windows-zippen från [Utgåvor](https://github.com/Vonsek/Anton/releases) eller bygg lokalt enligt instruktionen nedan.
2. Packa upp den i en egen skrivbar mapp. Starta `jarvis.exe`. Låt `jarvis-mcp.exe` ligga bredvid. Filnamnen finns kvar för kompatibilitet.
3. Öppna **Inställningar → Motorer**. Installera och logga in i en motor som du har tillgång till. Anton har stöd för bland annat Claude Code, Codex, OpenCode och Antigravity.
4. Välj **Detaljer** i huvudchatten och ange motor, modell och konto för Anton. Prova först i en tom projektmapp.

**Du använder dina egna konton.** Inga abonnemang eller API-nycklar följer med. En modell eller extern tjänst kan debitera ditt konto. Kolla inställningarna innan du delegerar arbete. Kodteam med DeepSeek Flash kräver tillgång till OpenCode Go och en separat motor för planering och granskning.

## Prova ett första mål

> Planera en enkel webbplats för en bokklubb. Dela upp arbetet i tre milstolpar med tydliga godkännandekrav. Börja med planen och vänta med att skriva kod.

Huvudchatten håller ihop svaren från projekten. I projektvyn kan du följa arbetet eller skriva direkt till ett team. En uppgift som är klar på tavlan kan fortfarande sakna testbevis eller bekräftad driftsättning.

Se [Hitta i Anton](docs/feature-map.md) för en guide till menyer och projektvyer.

## Mobil

För mobilwebben behöver du ha Anton igång på datorn. Installera Tailscale på dator och telefon och anslut dem till samma privata nätverk. Öppna **Inställningar → Kopplingar → Mobilappen** på datorn och följ anvisningarna. Behandla länken och QR-koden som en nyckel till din dator.

Det finns också en [iPhone-app](ios/README.md) för egen byggning. Mobilwebben kan användas direkt utan att signera en iOS-app.

## Lokala filer och behörigheter

- Anton skapar normalt mappen `data` bredvid programmet. Där finns bland annat konversationer, projektinställningar och uppgifter. Säkerhetskopiera mappen innan du uppdaterar. Dela aldrig din använda programmapp.
- Dela bara den publicerade zippen eller länken till repot. Lägg inte ut loggar, mobilens anslutningslänk, skärmdumpar med privata uppgifter eller egna konfigurationsfiler.
- Agenter och lokala projektkommandon kan arbeta med filer med ditt användarkontos behörigheter. Granska behörigheterna och öppna bara projekt du litar på. Projektkopior är ingen OS-sandlåda.
- Mobilåtkomst, automatisk uppdatering, schemalagd självutveckling och bevakning av överlämningsmappar är avstängda från början.

## Bygg själv

Använd Windows x64, stabil Rust med MSVC, Visual Studio Build Tools med C++ och Windows SDK samt Git. Öppna PowerShell i repots rot.

```powershell
cargo build --locked --release -p jarvis-app --bins
.\target\release\jarvis.exe
```

Båda programfilerna finns i `target\release`. För en separat testprofil kan du sätta `$env:JARVIS_HOME` till en tom mapp i samma PowerShell-fönster innan du startar programmet.

```powershell
cargo test --locked --workspace --no-fail-fast -- --test-threads=1
node scripts/glod-cadence.cjs
python scripts/check-public.py
```

### Skapa en ren zip för Windows

Bygg från en ren utcheckning. Kör sedan följande i PowerShell med Python 3.11 eller senare. Skriptet hämtar programfilerna med namn och lägger till instruktioner, licenser och kontrollsummor. Det packar aldrig en hel användarmapp. Dela enbart ett paket från ett rent bygge som du har granskat.

```powershell
$homeCargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
cargo tree --locked -p jarvis-app --edges normal --target x86_64-pc-windows-msvc --prefix none --format '{p}' | Set-Content -Encoding utf8 target/windows-tree.txt
python scripts/windows_portable.py --bin-dir target/release --out dist --cargo-home $homeCargo --tree target/windows-tree.txt
```

Varje zip får en egen `.sha256`. Kontrollera filen med `Get-FileHash -Algorithm SHA256` och jämför med kontrollsumman på utgåvans sida. Kontrollsumman kan upptäcka en ändrad eller ofullständig fil. Programmen är osignerade.

Under **Actions** kan den som har skrivrättighet starta separata Windows- och iPhone-byggen. Inget bygge startar automatiskt vid push. En lokal Mac behövs för att signera i Xcode med eget utvecklarteam enligt [iPhone-instruktionen](ios/README.md).

## Licenser

Rust-paketen anger MIT i [Cargo.toml](Cargo.toml). Se [THIRD_PARTY.md](THIRD_PARTY.md) och [typsnittens licenser](assets/fonts). Tredjepartskomponenternas egna villkor gäller.
