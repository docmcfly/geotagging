# TODO – Tests

Punkte zum Ausprobieren in der laufenden Anwendung. Vorher eine alte, noch offene Instanz schließen.
Zum Schreiben von GPS-Daten nur **Kopien** deiner Fotos verwenden.

## 1. Start und Sprache

- [ ] `./po/build.sh`, dann `cargo run`: Oberfläche ist deutsch.
- [ ] `LANGUAGE=en cargo run`: Oberfläche ist englisch.
- [ ] Ohne gewählten Ordner zeigt die Karte deine Region.

## 2. Panels

- [ ] Ordner ohne Unterordner: ein Klick lädt. Ordner mit Unterordnern: erster Klick klappt auf, zweiter lädt.
- [ ] Fotos mit GPS haben den Marker im Panel.
- [ ] Hoch- und Querformat sind in Panel und Gruppen-Ansicht vollständig zu sehen, auch bei kleinstem und größtem Zoom des Panels.
- [ ] Gruppen-Ansicht mit nur zwei Fotos: die Zellen bleiben oben und werden nicht in die Länge gezogen.
- [ ] Zähler in der Fußzeile und in der Kopfleiste stimmen, Einzahl und Mehrzahl sind richtig.

## 3. Karte

- [ ] Nach dem Laden ist die Karte scharf und zeigt alle Fotos.
- [ ] Doppelklick auf einen Sammelmarker zoomt, Einfachklick fächert auf, `Esc` schließt.
- [ ] Klick auf ein Foto im Panel zentriert die Karte darauf.

## 4. Koordinaten übernehmen

- [ ] Foto ohne GPS wählen, Rechtsklick auf die Karte, bestätigen: Marker erscheint, Symbol im Panel erscheint.
- [ ] Ordner neu laden: die Koordinaten sind noch da.
- [ ] Schreibgeschützte Datei (`chmod a-w`): Dialog nennt die Datei und den Grund. Wird sie doch geändert, Bescheid geben.

## 5. Einstellungen

- [ ] `Strg+,`: Farbe ändern, Rahmen auf der Karte ändern sich sofort und bleiben nach Neustart.

## 6. Abschluss

- [ ] README lesen, vor allem „Limitations“ und „Known issues“.
- [ ] TODO löschen (diese Datei).
