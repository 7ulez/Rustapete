# Rustapete

Schneller Wallpaper-Wechsler für Windows im Omarchy-Stil, mit animierten Hintergründen, geschrieben in Rust. Das Programm heißt `omawall`.

![Code-Szenen](vorschau/Code%202.png)

Weitere Vorschauen: [Code](vorschau/Code.png) · [Claude](vorschau/Claude.png). Die dunklen Ecken liegen außerhalb der vier Monitore, für die die Szenen entworfen sind.

## Starten

Unter [Releases](https://github.com/7ulez/Rustapete/releases/latest) das ZIP laden und an einen festen Ort entpacken. Den Inhalt von `szenen` nach `Bilder\Wallpapers` kopieren (jeder Unterordner ist ein Theme) und `omawall.exe` doppelklicken. Die Datei ist nicht signiert, Windows kann deshalb beim ersten Start warnen. omawall läuft im Tray; beim ersten Start öffnet sich die Auswahl.

## Tasten

| Taste | Wirkung |
|---|---|
| `Ctrl+Alt+W` | Auswahl öffnen / schließen |
| `Ctrl+Alt+→` / `←` | nächstes / voriges Bild |
| `Ctrl+Alt+R` | zufälliges Bild |

In der Auswahl:

| Taste | Wirkung |
|---|---|
| `←` `→`, Mausrad | blättern |
| `Enter` | auf allen Monitoren setzen |
| `Shift+Enter` | nur auf diesem Monitor setzen |
| Rechtsklick auf ein Bild | Effekt darüberlegen, über alle Monitore strecken oder löschen (Papierkorb) |
| Schalter „Parallax“ | Effekt an / aus, auch im Tray |
| Schalter „Alle Monitore“ | ein Wallpaper über alle Monitore strecken, auch im Tray |
| `Tab` | Theme (Unterordner) wechseln |
| Leiste über dem Bild, `Strg+1` … `Strg+4` | nur Bilder, Videos oder Szenen zeigen (1 = alle); gilt zusammen mit Theme und Suche |
| Tippen | suchen |
| `Esc` | Suche löschen, sonst schließen |

## Bilder

Alles in `%USERPROFILE%\Pictures\Wallpapers`. Jeder Unterordner ist ein Theme.

- Standbilder: JPG, PNG, BMP, WebP
- Parallax: ein Ordner `Name.parallax` mit Ebenen als PNG, `01.png` ganz hinten, die höchste Nummer ganz vorn (ab der zweiten mit Transparenz)
- Animiert: GIF, MP4, MOV, WebM, MKV, WMV, AVI (Videos laufen stumm in Schleife; welche Codecs gehen, hängt von Windows ab)

Liegt neben einem Video ein gleichnamiges Bild (`x.mp4` und `x.webp`, so liefert Omarchy sie aus), erscheint nur das Video. Inhaltsgleiche Bilder und das Omarchy-Logo in anderen Farben zeigt „Alle“ nur einmal; im jeweiligen Theme bleiben sie sichtbar.

Acht Parallax-Hintergründe in Omarchy-Farben zeichnet `cargo run --release --example parallax_art -- <Ordner>`.

Der Ordner `Demo` enthält fünf Beispiele und kann gelöscht werden.

## Mehr Bilder (online)

Im Tray „Mehr Wallpaper (online)…“ oder `omawall online`; in der Auswahl liegt „Online“ zwei `Shift+Tab` vor „Alle“. Dort stehen Bilder aus [dharmx/walls](https://github.com/dharmx/walls) als kleine Vorschau. Klick oder `Enter` auf das große Bild lädt das Original nach `Wallpapers\walls` und setzt es; die Auswahl bleibt offen.

Die Vorschauen verkleinert der Dienst wsrv.nl, die Originale kommen von GitHub. Geladen wird nur, wenn „Online“ offen ist. Vorschauen liegen in `%USERPROFILE%\.config\omawall\previews` und können gelöscht werden.

### Animierte Wallpaper

Im Tray „Animierte Wallpaper (online)…“, `omawall animated` oder ein `Shift+Tab` vor „Alle“. Die Vorschau ist ein Standbild, Klick oder `Enter` lädt die Animation nach `Wallpapers\walls\animiert`. Die Videos (WebM) stammen von [Wikimedia Commons](https://commons.wikimedia.org), Urheber und Lizenz stehen in der Auswahl; dazu kommen ein paar GIFs aus dharmx/walls. Für die Videos braucht Windows die „VP9 Video Extensions“ (bei Windows 11 meist dabei).

Unter jedem Bild steht seine Auflösung.

## Echtzeit-Szenen

`Name.szene` ist kein Video, sondern Shader-Code (HLSL), aus dem die Grafikkarte Hintergrund und Partikel live berechnet: scharf in jeder Auflösung, ohne Schleifensprung, mit Reaktion auf die Maus (solange Parallax an ist). 53 Stück liegen im Ordner `szenen` des Projekts und unter `Wallpapers`:

- `Szenen`: 23 allgemeine Szenen.
- `Code` (20): 10 PRINT, Binärer Wasserfall, Code-Drache, Compiler-Uhrwerk, Die erste Motte, Fraktal aus Zeichen, Git-Baum, Himmelswal, Kathedrale des Codes, Klammergalaxie, Neongasse, Ozean aus Code, Platinenstadt, Quietscheente, Rekursion, Sternbilder der Sprachen, Tastengebirge, Terminal-Planet, Vulkan der Fehler, Zeichensturm.
- `Claude` (10): Aufmerksamkeit, Bibliothek der Antworten, Clawd im All, Clawds Nachtschicht, Funkensonne, Kintsugi, Koi und Funken, Leuchtturm, Papiertheater, Pusteblume.

`Code` und `Claude` sind als ein Bild über alle vier Monitore entworfen (Schalter „Alle Monitore“ in der Auswahl).

Szenen können Schrift zeichnen: `schrift(f, zeichen, w)` malt ein ASCII-Zeichen, Partikel mit `form` ab 33 sind Buchstaben, und Kopfzeilen `// text: …` (je 64 Zeichen) werden als eingefärbter Quelltext mit `code(q, w)` gezeichnet. Das Schriftbild `src/schrift.png` (JetBrains Mono, SIL OFL) erzeugt `examples/schriftatlas.ps1`. Dazu gibt es `funke(q)` und `clawd(…)`.

Eigene Szenen: eine vorhandene Datei kopieren und ändern. Sie enthält

- `float3 hintergrund(float2 uv, float2 p)`: Farbe eines Bildpunkts; `p` hat die Mitte bei 0, die Höhe reicht von -0.5 bis 0.5
- optional die Kopfzeile `// partikel: 5000` und `Teil teil(uint id, float4 z)`: Lage, Größe, Farbe und Form eines Teilchens; `z` sind vier feste Zufallszahlen
- dazu `zeit`, `maus`, `seiten` und die Hilfsfunktionen aus `src/szene.hlsl`

`omawall bild <szene> <ziel.png> [sekunde] [breite] [höhe]` zeichnet ein Standbild zum Ausprobieren. Fehler stehen mit Zeilennummer in `omawall.log`.

`scene_fps = 30` in der `config.toml` spart Strom (Standard 60). Verdeckt ein maximiertes Fenster den Monitor, pausiert die Szene.

## Über alle Monitore strecken

Schalter „Alle Monitore“ in der Auswahl, Rechtsklick auf ein Bild, Tray oder `omawall span`. Das Wallpaper liegt dann als ein großes Bild hinter allen Monitoren, so wie sie in den Windows-Anzeigeeinstellungen angeordnet sind. Geht mit Bildern, Videos, Szenen und Effekten. Was über die Monitore hinausragt, wird abgeschnitten. Beim Ausschalten zeigt jeder Monitor wieder sein eigenes Bild; `Shift+Enter` gilt solange für alle.

## Umgebungslicht

Schalter „Umgebungslicht“ in der Auswahl, Tray oder `omawall ambient`. Nur der Hauptmonitor zeigt das Wallpaper, die anderen leuchten in seinen Farben: Was links im Bild leuchtet, färbt den linken Monitor, und so weiter. Bei Videos und Szenen wandert das Licht live mit. Bildwechsel gelten solange für den Hauptmonitor; beim Ausschalten zeigt jeder Monitor wieder sein eigenes Bild. „Alle Monitore“ und „Umgebungslicht“ schließen sich aus. Der Hauptmonitor ist der, den Windows als Hauptanzeige führt.

## Effekte über Bildern

Rechtsklick auf ein Bild → „Effekt“: Schnee, Regen, Nebel, Glühwürmchen, Funken, Lichtstaub, Kirschblüten, Herbstlaub, Sternschnuppen oder Blasen. Geht mit jedem Wallpaper, auch mit Videos und Szenen. Der Effekt gehört zum Bild und kommt mit ihm wieder; die Bilddatei bleibt unverändert. Gespeichert wird er in `state.toml`.

`omawall effect Schnee` legt ihn über das, was gerade zu sehen ist, `omawall effect aus` nimmt ihn weg.

Der Code liegt in `effekte` und wird fest eingebaut. Wie eine Szene, aber mit der Kopfzeile `// effekt` und statt `hintergrund` optional `float4 schicht(float2 uv, float2 p)`, deren Farbe schon mit der Deckkraft multipliziert ist.

## Einstellungen

`%USERPROFILE%\.config\omawall\config.toml` (auch über das Tray-Menü). Danach im Tray „Einstellungen neu laden“.

```toml
folders = ['C:\Users\DEINNAME\Pictures\Wallpapers']
transition = "grow"        # grow, wipe, fade, none
transition_ms = 350
pause_when_covered = true  # Animation anhalten, wenn ein Fenster den Monitor verdeckt
parallax = 0.05            # wie weit das Bild der Maus folgt
parallax_enabled = true    # der Schalter
hotkey_picker = "Ctrl+Alt+W"
```

Fehler stehen in `omawall.log` im selben Ordner.

## Mit Windows starten

Schalter „Mit Windows starten“ in der Auswahl, Eintrag im Tray-Menü oder `omawall autostart`.

## Befehlszeile

```
omawall next | prev | random | pick | online | animated | parallax | set <datei> | effect <name> | span | ambient | autostart | quit
```

## Hinweis

Wallpaper Engine, Lively und ähnliche Programme zeichnen auf dieselbe Ebene. Am besten nur eines davon laufen lassen.

## Selbst bauen

```
cargo build --release
```

Die exe liegt danach unter `target\release\omawall.exe`.

## Lizenz

[MIT](LICENSE). Ausgenommen ist das Schriftbild `src/schrift.png`: Es ist aus [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) erzeugt und steht unter der [SIL Open Font License 1.1](https://openfontlicense.org). Online geladene Bilder und Videos behalten die Lizenz ihrer Urheber.
