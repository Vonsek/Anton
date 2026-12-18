# Anton för iPhone

Appen ansluter till den Anton-instans som körs på din egen dator. Den kräver iOS 17 eller senare.

## Egen installation

1. Installera Xcode och XcodeGen på en Mac. Kör följande från mappen `ios`.

   ```sh
   swift test --package-path JarvisKit
   python3 -m unittest discover -s scripts
   xcodegen generate
   open Jarvis.xcodeproj
   ```

2. Välj ditt utvecklarteam i Xcode för appen, delningstillägget och statuswidgeten. Anpassa appidentifierare och appgrupper för ditt konto. Behåll separata grupper för status och delning. Uppdatera motsvarande gruppnamn i Swift-koden och `project.yml` tillsammans.
3. Bygg på telefonen. Starta Anton på datorn och aktivera **Inställningar → Kopplingar → Mobilappen**. Följ anvisningarna för Tailscale och parkoppla med din egen QR-kod.

En osignerad IPA behöver signeras innan den kan startas på en iPhone. Widgeten och Live Activities kräver att rätt appgrupp finns i signeringen. En uppdaterad vy i förgrunden garanterar inte bakgrundsuppdateringar. Använd mobilwebben om du bara vill ansluta från Safari.

Dela inga parkopplingslänkar eller mobilnycklar. Om du byter dator, koppla från den tidigare anslutningen och parkoppla på nytt.
