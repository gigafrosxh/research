# Rusty

Ein Browser in Rust, der Webbrowser, Datei-Explorer und eigene Suchmaschine in
einem Fenster vereint. Webseiten zeigt Rusty über die unabhängige
[Servo-Engine](https://servo.org), nicht über Chromium oder Firefox.
Die Oberfläche ist im Stil von macOS gehalten, mit Farben, die an Rust erinnern.

> Status: **0.1.0, erster Prototyp.** Vieles ist noch einfach gehalten.

## Funktionen in 0.1.0

- **Tabs**, die eine Webseite, einen Ordner, die Startseite oder Suchergebnisse zeigen
- **Adressleiste** für alles: URL, Suchbegriff oder Ordnerpfad (`~/Documents`)
- **Webseiten** über Servo (Software-Rendering, Maus, Scrollen, Tastatur)
- **Datei-Explorer** nach dem Vorbild von rustyfiles: Ordner werden im Hintergrund
  gelesen, damit die Oberfläche nie hängt. Sortieren, Filtern, versteckte Dateien,
  Brotkrumen-Pfad, Vorschau mit der Leertaste, Öffnen mit Doppelklick
- **Seitenleiste** mit Favoriten, Orten und Tags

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

## Fahrplan

| Version | Inhalt |
| --- | --- |
| 0.1.0 | Prototyp: Fenster, Tabs, Servo, Datei-Explorer, Release-Builds |
| 0.2.0 | Eigene Suchmaschine: Crawler, lokaler Index, Suche in der Adressleiste |
| 0.3.0 | Tempo messen und verbessern, Themes und Einstellungen |
| 0.4.0 | Verknüpfung mit Folio |

Details stehen in den [Milestones](https://github.com/gigafrosxh/research/milestones).

## Mitarbeiten

- Nie direkt auf `main` pushen: Jede Änderung kommt über einen Feature-Branch und Pull Request.
- Ausführliche Commit-Messages.
- Keine Secrets, Tokens oder `.env`-Dateien einchecken.
- Jede Aufgabe hat ein Issue mit passenden Labels.
