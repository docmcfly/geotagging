# Geotagging

A GNOME application that adds GPS coordinates to photos which have none. The map is in the middle, two independent photo panels are on its left and right. Photos that already carry a position appear on the map as thumbnails. You select photos without a position, right click the place on the map and apply its coordinates to them.

Written in Rust with GTK 4, libadwaita and libshumate. This is an early alpha.

## Change log

Not every version listed here has been released. Especially during larger restructurings, intermediate steps are listed as versions of their own, so that it stays clear how the finally released state was reached.

* 0.4.0 :: UPD: A double click (or `Enter`) on a photo in a panel shows it on the map; a single click only selects. Merged groups fan out on a double click and offer a context menu. The mouse pointer is an arrow while the right button is pressed, the menu opens on release.
* 0.3.0 :: UPD: Thumbnails in the panels and in the group view show the whole picture in a square box instead of cropping it.
* 0.2.0 :: ADD: Translation support via gettext. English is the source language, a German translation is included.
* 0.2.0 :: DOC: README added, code comments in English, SPDX license headers.
* 0.1.0 :: ADD: Alpha version with two photo panels, map with grouped markers and fan-out, writing GPS coordinates into JPEG files, preferences for the panel colors, license GPL-3.0-or-later.

## Requirements

* GTK 4.12 or newer, libadwaita 1.5 or newer, libshumate 1.5 or newer, gexiv2
* Rust 1.88 or newer (developed with 1.95)
* Internet access for the map tiles (OpenStreetMap)
* Optional: GeoClue, to center the map on your location at startup
* Optional: gettext, to build the translations

On Ubuntu:

```sh
sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev libshumate-dev libgexiv2-dev gettext
```

## Limitations

* Only JPEG files (`.jpg`, `.jpeg`).
* Coordinates can only be applied to photos that have no position yet.
* No altitude is written.
* The files are changed directly. There is no backup and no undo.
* Above a map scale of about 1 km, groups with more than 12 subgroups cannot be fanned out. Zoom in first.
* There is no installation package yet. The application runs from the source folder.

## Installation

```sh
git clone https://github.com/docmcfly/geotagging.git
cd geotagging
./po/build.sh   # compiles the translations
cargo run
```

Without `./po/build.sh` the application appears in English.

Tests need a display, for example a virtual one:

```sh
xvfb-run -a cargo test
```

## Configuration

Open the preferences with the main menu or `Ctrl+,` to choose the color of each panel. Photos on the map get a frame in the color of the panel they come from. A group with photos from both panels has a white frame.

The settings are stored in `~/.config/geotagging/settings.ini`.

## Using

### Choosing photos

Each panel starts at your "Pictures" folder. The icon button in the panel header chooses another root folder, the folder name opens the tree of its subfolders. A click on a folder without subfolders loads its photos. A folder with subfolders is expanded by the first click and loaded by the second.

Thumbnails are square and always show the whole picture; the free space is shaded.

Photos with GPS coordinates carry a marker in the panel. The footer shows the number of photos and changes the thumbnail size.

### The map

While no folder is loaded, the map shows the region of your time zone, or your location if GeoClue provides it.

Photos within 10 m form a group. Groups that would overlap on screen are merged into one marker:

* Double click fans the groups out on a circle, with lines to their real positions. A click on the empty map or `Escape` closes the fan.
* At large scales with more than 12 subgroups the marker shows a magnifier; a double click then zooms in until the groups separate.
* Right click offers the same, and "Show group photos…".

A double click (or `Enter`) on a photo in a panel centers the map on it and shows it as the thumbnail of its group.

### Applying coordinates

1. Select one or more photos without GPS in the panels (`Ctrl` or `Shift` for several).
2. Right click the place on the map, or a marker with a tip to take over its position. The menu opens when you release the button.
3. Choose "Apply coordinates…" and confirm.

If a marker stands for several photos, the context menu also offers "Show group photos…".

## Known issues

* The photo counter in the panel footer is not updated after coordinates have been written.
* The compass directions in coordinates (N, S, E, W) are not translated.
