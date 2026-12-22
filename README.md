# Rusty

Ein Browser in Rust, der Webbrowser, Datei-Explorer und eigene Suchmaschine in
einem Fenster vereint. Webseiten zeigt Rusty über die unabhängige
[Servo-Engine](https://servo.org), nicht über Chromium oder Firefox.
Die Oberfläche ist im Stil von macOS gehalten, mit Farben, die an Rust erinnern.

> Status: **0.16.2, mit Bildschirmfotos, geteilter Ansicht, Code- und Markdown-Vorschau, Tracker-Blocker, Downloads, Datei-Uploads und Seitenzoom pro Website.** Vieles ist noch einfach gehalten.

## Funktionen

- **Tabs**, die eine Webseite, einen Ordner, die Startseite oder Suchergebnisse zeigen
- **Adressleiste** für alles: URL, Suchbegriff oder Ordnerpfad (`~/Documents`)
- **Webseiten** über Servo (Software-Rendering, Maus, Scrollen, Tastatur)
- **Datei-Explorer** nach dem Vorbild von rustyfiles: Ordner werden im Hintergrund
  gelesen, damit die Oberfläche nie hängt. Sortieren, Filtern, versteckte Dateien,
  Brotkrumen-Pfad, Vorschau mit der Leertaste, Öffnen mit Doppelklick.
  Ab 0.4.0 auch Dateien verwalten: neuer Ordner, Umbenennen direkt in der Liste,
  Kopieren, Ausschneiden, Einfügen und In den Papierkorb, per Tastatur oder Rechtsklick
- **Bildschirmfoto der Seite** (ab 0.16.0, ⌘⇧B oder Kontextmenü): speichert den sichtbaren Teil als PNG im Download-Ordner; **Adresse kopieren** mit ⌘⇧C
- **Geteilte Ansicht** (ab 0.15.0, ⌘\\ oder Rechtsklick auf einen Tab → „Daneben anzeigen“): zwei Tabs nebeneinander, etwa Doku und Explorer. Ein Klick wählt die aktive Hälfte, die Trennlinie lässt sich ziehen, das Verhältnis wird gemerkt
- **Code- und Markdown-Vorschau** (ab 0.14.0): Die Vorschau mit der Leertaste färbt Quelltext (Rust, Java, Kotlin, Swift, Go, C/C++, Python, JavaScript/TypeScript, Shell, TOML, YAML, JSON, HTML/XML, CSS) mit Zeilennummern und zeigt Markdown formatiert, umschaltbar auf den Quelltext
- **Befehlspalette** (ab 0.5.0, ⌘K): Befehle, offene Tabs, Lesezeichen, Orte und Verlauf
  in einem Suchfeld, mit unscharfer Suche
- **Tabs** lassen sich per Ziehen umsortieren; ⌘⇧T holt geschlossene Tabs zurück
- **Dateien hochladen** (ab 0.11.0) über eine eigene Dateiauswahl im Stil des Explorers, mit `accept`-Filter und Mehrfachauswahl
- **Seitenzoom pro Website** (ab 0.11.0, ⌘+/⌘−/⌘0 im Web-Tab), wird pro Host gemerkt
- **Downloads** (ab 0.12.0): Ein Klick auf einen Link mit `download`-Attribut oder auf eine Datei wie `.zip` oder `.dmg` lädt sie in den Download-Ordner, ebenso „Link herunterladen“/„Bild speichern“ im Kontextmenü. Fortschritt und Liste in der Symbolleiste, „Im Explorer zeigen“. Downloads, die eine Seite ohne echten Klick anstößt (Skript, Frame, Weiterleitung), mehr als drei Klick-Downloads in zehn Sekunden und Ziele im lokalen Netz warten auf „Speichern“. Kommt unter einer Datei-Adresse eine Webseite, erscheint sie im Tab, der sie wollte. Ob ein echter Klick vorlag, prüft Rusty selbst, nicht ein Skript in der Seite; je Seite warten höchstens fünf Rückfragen. Unter macOS bekommen geladene Dateien das Quarantäne-Merkmal. Noch ohne Cookies der Seite, Downloads hinter einer Anmeldung gehen daher noch nicht. Ebenso werden Formulare (POST), deren Ziel wie eine Datei aussieht, als normaler Abruf geladen, weil Servo die Methode einer Navigation nicht verrät
- **Tracker-Blocker** (ab 0.13.0): blockiert Anfragen an bekannte Analyse- und Werbedienste, nie die besuchte Website selbst oder deren eigene Domains (Public-Suffix-Liste, dazu bekannte Paare wie facebook.com/fbcdn.net). Das Schild in der Symbolleiste zeigt, was blockiert wurde, und setzt Ausnahmen pro Website. Eigene Domains kommen in `blocklist.txt` im Konfigurationsordner (eine pro Zeile oder Hosts-Format); abschalten lässt er sich in den Einstellungen
- **Web-Steuerelemente** (ab 0.10.0): `alert`/`confirm`/`prompt` als Dialog, Auswahllisten und Farbwähler, deutsches Kontextmenü, `target=_blank` und `window.open` öffnen neue Tabs, Mauszeiger und Link-Adresse in der Statusleiste
- **Startseite** (ab 0.9.0) mit meistbesuchten Seiten aus dem Verlauf und zuletzt geöffneten Ordnern
- **Ordnergröße berechnen** im Explorer (ab 0.9.0, Rechtsklick), Hardlinks einmal gezählt
- **Leseansicht** (ab 0.8.0, Cmd+Shift+R): Artikel ohne Navigation und Werbung, Schrift einstellbar
- **ZIP-Archive** im Explorer (ab 0.8.0): Inhalt in der Vorschau, Entpacken per Rechtsklick, geschützt gegen Zip-Slip und Zip-Bomben
- **Duplizieren und Komprimieren** im Explorer (ab 0.19.0, Rechtsklick): „name Kopie.ext“ wie im Finder; ZIP aus Dateien und Ordnern, ohne je etwas zu überschreiben
- **Auf der Seite suchen** mit Cmd+F (ab 0.7.0), Treffer markiert, Enter springt weiter
- **Suche in Unterordnern** im Explorer (ab 0.7.0, Cmd+F zweimal oder Schalter neben dem Filter)
- **Rasteransicht** im Explorer (ab 0.6.0) mit Miniaturen für Bilder
- **Angeheftete Tabs** (ab 0.6.0, Rechtsklick auf einen Tab), schmal und links
- **site:-Filter** in der eigenen Suche (`rust site:rust-lang.org`), Suchwörter hervorgehoben
- **Mehrfachauswahl** im Explorer (⌘-Klick, ⇧-Klick, ⌘A) und **Bildvorschau** mit der Leertaste
- **Tags** (ab 0.4.0) für Dateien und Ordner per Rechtsklick; ein Klick auf einen Tag in
  der Seitenleiste zeigt alles mit diesem Tag
- **Verlauf** (ab 0.4.0, `rusty:history` oder ⌘Y) und **Vorschläge** in der Adressleiste
  aus Lesezeichen und Verlauf
- **Seitenleiste** mit Favoriten, Orten, Tags und letzten Suchen
- **Eigene Suchmaschine** (ab 0.2.0): ein höflicher Crawler (beachtet `robots.txt`
  und `Crawl-delay`, wartet pro Website mindestens 1 s, respektiert `noindex`/`nofollow`)
  baut einen lokalen Volltext-Index mit [tantivy](https://github.com/quickwit-oss/tantivy).
  Suchbegriffe in der Adressleiste landen auf Rustys Ergebnisseite mit Sofortantwort,
  Seitenwechsel und einem Reiter **Dateien** für die Suche im Benutzerordner.
  Den Crawler steuerst du auf der Seite **Suchindex** (`rusty:index`).
  Es werden keine Suchanfragen an fremde Dienste geschickt. Öffentliche Seiten, die du
  besuchst, kann Rusty auf Wunsch ebenfalls aufnehmen (Einstellungen, ab Werk aus;
  Adressen mit Parametern oder Zugangsdaten nie).
- **Einstellungen** (ab 0.3.0, `rusty:settings` oder ⌘,): Dunkel, Hell oder wie das
  System, Akzentfarben Rost, Kupfer, Ferris und Patina, Zoom der Oberfläche,
  Startverhalten, versteckte Dateien, Suchverlauf
- **Lesezeichen** mit dem Stern oder ⌘D; die ersten zwölf erscheinen als Favoriten in der Seitenleiste
- **Lesezeichen verwalten** (ab 0.17.0, `rusty:bookmarks` oder ⌥⌘B): suchen, umbenennen, Adresse ändern,
  sortieren, löschen; **Import** der HTML-Datei aus Safari, Chrome, Firefox oder Edge (ohne Duplikate)
  und **Export** als HTML in den Download-Ordner
- **Leseliste** (ab 0.18.0, `rusty:reading`): ⌘⇧L, die Befehlspalette oder „Später lesen“ im Kontextmenü merkt
  eine Seite für später; Ungelesenes steht oben, Öffnen markiert als gelesen, Gelesenes lässt sich gesammelt entfernen
- **Sitzung**: Rusty merkt sich die offenen Tabs und öffnet sie beim nächsten Start wieder.
  Einstellungen, Verlauf und Lesezeichen liegen in
  `~/Library/Application Support/Rusty/settings.json` (Windows: `%APPDATA%\Rusty`)
- Servo startet erst, wenn die erste Webseite geöffnet wird. So ist Rusty schnell
  da, wenn du nur Dateien oder die Suche brauchst

## Tastenkürzel

| Kürzel | Aktion |
| --- | --- |
| ⌘T | Neuer Tab |
| ⌘W | Tab schließen |
| ⌘L | Adressleiste |
| ⌘R | Neu laden |
| ⌘E | Neuer Datei-Tab im Benutzerordner |
| ⌘[ / ⌘] | Zurück / Vor |
| ⌘⇧S | Seitenleiste ein/aus |
| ⌘, | Einstellungen |
| ⌘D | Lesezeichen setzen/entfernen |
| ⌥⌘B | Lesezeichen verwalten |
| ⌘⇧L | Seite auf die Leseliste |
| ⌘Y | Verlauf |
| ⌘K | Befehlspalette |
| ⌘1 … ⌘8, ⌘9 | Zu Tab 1 bis 8, zum letzten Tab |
| Ctrl+Tab / Ctrl+⇧Tab | Nächster / vorheriger Tab |
| ⌘⇧T | Geschlossenen Tab wieder öffnen |
| ⌘A, ⌘-Klick, ⇧-Klick | Mehrere Dateien auswählen |
| F2 | Umbenennen im Datei-Explorer |
| ⌘C / ⌘X / ⌘V | Kopieren / Ausschneiden / Einfügen im Datei-Explorer |
| ⌘⌫ | In den Papierkorb |
| ⌘⇧N | Neuer Ordner |
| ⌘+ / ⌘− / ⌘0 | Zoom größer / kleiner / 100 % |
| Leertaste | Vorschau im Datei-Explorer |

## Starten

Fertige Programme für macOS und Windows hängen an jedem
[Release](https://github.com/gigafrosxh/research/releases).

macOS: Die App ist nicht notarisiert. Beim ersten Start mit Rechtsklick auf
`Rusty.app` → **Öffnen** bestätigen.

### Selbst bauen

Voraussetzung: [Rust](https://rustup.rs) (stable). Auf macOS zusätzlich die
Xcode Command Line Tools (`xcode-select --install`).

```sh
cargo run --release -p rusty
```

Der erste Build kompiliert Servo und dauert je nach Rechner 15 bis 40 Minuten.
Für schnelle Versuche reicht `cargo run -p rusty` ohne `--release`.

### Suchindex über die Kommandozeile

```sh
cargo run -p rusty-search --bin rusty-crawl -- crawl --max 300 https://www.rust-lang.org/
cargo run -p rusty-search --bin rusty-crawl -- search ownership borrowing
cargo run -p rusty-search --bin rusty-crawl -- stats
```

Der Crawler verbindet sich direkt und ignoriert einen System-Proxy, weil ein
Proxy die Ziele selbst auflöst und damit die Sperre für lokale Adressen umgeht.
Wer über einen Proxy crawlen muss, setzt `RUSTY_CRAWLER_PROXY=1`.

### Tempo messen

```sh
RUSTY_TIMING=1 cargo run --release -p rusty          # Zeit bis zum ersten Bild
cargo run --release -p rusty-search --example bench  # Auswertung, Index, Suche
```

## Fahrplan

| Version | Inhalt |
| --- | --- |
| 0.1.0 | Prototyp: Fenster, Tabs, Servo, Datei-Explorer, Release-Builds |
| 0.2.0 | Eigene Suchmaschine: Crawler, lokaler Index, Suche in der Adressleiste |
| 0.3.0 | Einstellungen, helles Design, Akzentfarben, Lesezeichen, Sitzung, Tempo-Messung |
| 0.4.0 | Dateioperationen, Verlauf mit Vorschlägen, Tags, besuchte Seiten im Index |
| 0.5.0 | Befehlspalette, Tabs, Mehrfachauswahl, Bildvorschau |
| 0.5.1 | Speichern im Hintergrund, ruhigerer Verlauf, Index aufräumen |
| 0.6.0 | Rasteransicht, angeheftete Tabs, site:-Filter, Umbenennen ohne Ersetzen |
| 0.6.1 | Review-Funde: Schutz vor DNS-Rebinding, Miniaturen, Vorschau, site:-Normalisierung |
| 0.7.0 | Suchen auf der Seite, Suche in Unterordnern |
| 0.8.0 | Leseansicht, ZIP-Archive ansehen und entpacken |
| 0.9.0 | Startseite mit meistbesuchten Seiten, Ordnergrößen |
| 0.10.0 | Dialoge, Auswahllisten, Farbwähler, Kontextmenü, neue Tabs aus Webseiten |
| 0.11.0 | Datei-Uploads mit eigener Dateiauswahl, Seitenzoom pro Website |
| 0.11.1 | Review-Funde: sichere Uploads, Auswahllisten ohne künstlichen Klick, ZIP und Ordnergrößen, Index bei Weiterleitungen |
| 0.12.0 | Downloads mit Fortschritt, Abbruch und Anzeige im Explorer |
| 0.13.0 | Tracker-Blocker mit Zähler, Ausnahmen pro Website und eigener Liste |
| 0.13.1 | Review-Funde der Downloads: nur echte Klicks ohne Rückfrage, Threads und Teildateien, Dateinamen |
| 0.13.2 | Zweites Review: Klick-Prüfung in Rust, Seite im richtigen Tab, Lese-Timeout, sicheres Umbenennen, www-Regeln und Public-Suffix-Liste im Blocker |
| 0.14.0 | Code-Vorschau mit Syntaxfarben, Markdown-Vorschau |
| 0.15.0 | Geteilte Ansicht: zwei Tabs nebeneinander |
| 0.16.0 | Bildschirmfoto der Seite, Adresse kopieren |
| 0.16.1 | Review-Funde: Markdown-Vorschau stabil, Eingaben nur an die aktive Hälfte, keine Klicks durch Popups |
| 0.16.2 | Parallele Downloads planen den Platz gemeinsam, längerer Lese-Timeout |
| 0.17.0 | Lesezeichen verwalten, importieren (Safari/Chrome/Firefox/Edge) und exportieren |
| 0.17.1 | Review-Funde: Dateiauswahl nur in der aktiven Hälfte, genauere Platzplanung, Import im Hintergrund |
| 0.18.0 | Leseliste: Seiten für später merken |
| 0.19.0 | Explorer: Duplizieren und Komprimieren |
| 0.19.1 | Review-Funde: Absturz in der Python-Vorschau, Enter in der Dateiauswahl, robustere Leseliste, Windows-Ordner als Lesezeichen |
| später | Verknüpfung mit Folio |

Details stehen in den [Milestones](https://github.com/gigafrosxh/research/milestones).

## Mitarbeiten

- Nie direkt auf `main` pushen: Jede Änderung kommt über einen Feature-Branch und Pull Request.
- Ausführliche Commit-Messages.
- Keine Secrets, Tokens oder `.env`-Dateien einchecken.
- Jede Aufgabe hat ein Issue mit passenden Labels.
