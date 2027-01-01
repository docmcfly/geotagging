# Geotagging

A GNOME application that adds GPS coordinates to photos which have none. The map is in the middle, two independent photo panels are on its left and right. Photos that already carry a position appear on the map as thumbnails. You select photos without a position, right click the place on the map and apply its coordinates to them.

Written in Rust with GTK 4, libadwaita and libshumate. This is an early alpha.

## Do you use it?

If you use Geotagging on your own photos, I would love to hear from you: [open an issue](https://github.com/docmcfly/geotagging/issues) with a few words on what you use it for and what is missing. If enough people use it, I will look into publishing it as a Flatpak.

## Change log

Not every version listed here has been released. Especially during larger restructurings, intermediate steps are listed as versions of their own, so that it stays clear how the finally released state was reached.

* 1.0.0 :: MTN: First stable release.
* 1.0.0 :: DOC: Users are invited to report that they use the app.
* 0.11.0 :: ADD: A row of buttons below the map shows all favorites: a click centers the map on one, photos can be dragged onto it, and it has the favorite's context menu.
* 0.10.0 :: ADD: Favorite places with an emoji and optional name, created from the context menu of the map; photos can be dragged onto them or get their position from the menu.
* 0.9.0 :: ADD: Photos can be dragged from a panel onto a marker to give them its position.
* 0.8.0 :: ADD: "Enter coordinates…" to apply or look up a typed or pasted position.
* 0.8.0 :: ADD: Help dialog with all mouse gestures and keys.
* 0.8.0 :: UPD: The map and its markers can be used with the keyboard, and screen readers get names for markers and photos.
* 0.8.0 :: UPD: Marker frames are split: the left half shows the left panel's color, the right half the right panel's.
* 0.8.0 :: UPD: The window with all photos of a group shows the panel of each photo with the same split frame.
* 0.8.0 :: FIX: Markers on the map show the color of their panel again instead of a white frame.
* 0.8.0 :: CLN: Examples and test data use the coordinates of the Kröpcke in Hanover.
* 0.7.0 :: UPD: Writing or removing coordinates keeps the date of the file.
* 0.7.0 :: MTN: Harmless warnings about photo metadata are hidden unless `G_MESSAGES_DEBUG` is set; own messages go through GLib logging.
* 0.7.0 :: ADD: The panels remember their folders, which can also be changed in the preferences. Photos can be sorted by name, date taken or whether they have coordinates.
* 0.7.0 :: UPD: A double click on a photo without coordinates opens it large.
* 0.7.0 :: UPD: The folder tree scrolls an expanded folder to the top and opens at the shown folder.
* 0.6.0 :: UPD: After coordinates have been applied, the selection in the panels is cleared.
* 0.6.0 :: ADD: A photo can be viewed large, from a panel or from the map, in its own window with zoom and paging, or opened in the image viewer of the system.
* 0.5.0 :: ADD: Context menu in the panels. GPS coordinates can be removed, from a panel or a marker, and "Apply coordinates…" now replaces existing positions after a warning. The photo counters follow these changes.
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
* No altitude is written.
* The file keeps its old modification date. A backup or sync tool that only looks at date and size could miss a change.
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

Open the preferences with the main menu or `Ctrl+,` to choose the color of each panel. The left half of a marker frame shows the color of the left panel, the right half that of the right panel, if photos from it are there. A half without photos stays white; the tip of a marker belongs to the left half. The window with all photos of a group frames each photo the same way.

The page "Folders" shows the root folder and the shown folder of each panel and lets you change them. A folder chosen outside the root becomes the root as well.

The settings are stored in `~/.config/geotagging/settings.ini`.

## Using

### Choosing photos

Each panel starts at your "Pictures" folder. The icon button in the panel header chooses another root folder, the folder name opens the tree of its subfolders. A click on a folder without subfolders loads its photos. A folder with subfolders is expanded by the first click and loaded by the second. The expanded folder moves to the top of the list. When the tree is opened again, it shows the current folder in bold.

At the next start each panel shows its last folder again, if it is still there. The sort button in the panel footer orders the photos by name, date taken, or with those without (or with) coordinates first.

Thumbnails are square and always show the whole picture; the free space is shaded.

Photos with GPS coordinates carry a marker in the panel. The footer shows the number of photos and changes the thumbnail size.

### Looking at a photo

Double click a photo without coordinates, or right click any photo in a panel:

* "View large" opens it in a window of its own, so that you can compare details with the map. The next photo is shown in the same window, and you can page through all photos of the panel.
* "Open externally…" opens it in the image viewer of your system.

In the large view the mouse wheel zooms, dragging moves the picture and a double click switches between the whole picture and the original size. Keys: `+` and `-` zoom, `0` fits the picture to the window, `1` shows the original size, `Page Up` and `Page Down` show the previous and next photo, `Escape` closes. The left and right arrow keys page as long as the whole picture is visible; in a zoomed picture the arrow keys move it.

### The map

"View large" is also in the context menu of a marker, and a click on a picture in "Show group photos…" opens it large. Both page through the photos of that place.

While no folder is loaded, the map shows the region of your time zone, or your location if GeoClue provides it.

Photos within 10 m form a group. Groups that would overlap on screen are merged into one marker:

* Double click fans the groups out on a circle, with lines to their real positions. A click on the empty map or `Escape` closes the fan.
* At large scales with more than 12 subgroups the marker shows a magnifier; a double click then zooms in until the groups separate.
* Right click offers the same, and "Show group photos…".

A double click (or `Enter`) on a photo in a panel centers the map on it and shows it as the thumbnail of its group. A photo without coordinates opens in the large view instead.

### Applying coordinates

1. Select one or more photos in the panels (`Ctrl` or `Shift` for several).
2. Right click the place on the map, or a marker with a tip to take over its position. The menu opens when you release the button.
3. Choose "Apply coordinates…" and confirm.

Afterwards the selection is cleared, so the next coordinate does not hit the same photos by mistake. Selected photos that already have a position get the new one. The confirmation dialog says how many positions will be replaced.

### Drag and drop

Drag a photo from a panel onto a marker to give it the marker's position; the usual confirmation follows. If the dragged photo is selected, all selected photos come along. Merged markers have no precise position and accept nothing: fan them out first and drop on one of the thumbnails.

### Favorites

"Create favorite…" in the context menu of a place or marker saves the position with an emoji and an optional name. A favorite is a large emoji on the map, or a small one on the corner of the photos there. Photos within 10 m gather around it, and two favorites cannot be closer than that. Give photos its position by dragging them onto it or with "Apply coordinates…"; "Edit favorite…" and "Delete favorite…" are in the same menu. Favorites are stored in the settings file and change no photos.

Below the map there is one button per favorite. A click centers the map on it, photos dropped on it get its position even if it is out of view, and a right click (or `Menu`, `Shift+F10`) opens its menu. The row is hidden while there are no favorites.

### Entering coordinates

"Enter coordinates…" in the main menu (`Ctrl+G`) takes a typed or pasted position, for example `52.3745, 9.7386`, `52,3745 9,7386`, `52°22'28"N 9°44'19"E` or a `geo:` address. "Show on map" flies there and opens the context menu; "Apply to selection" writes it into the selected photos after the usual confirmation.

### Keyboard

`F1` opens the help with all gestures and keys. `Tab` reaches the map and then its markers; `Enter` fans out a group or opens the menu of a marker, and the `Menu` key or `Shift+F10` opens context menus. With the map focused the arrow keys move it and `+` and `-` zoom.

### Removing coordinates

Right click a photo in a panel, or a marker with a tip, and choose "⚠ Remove coordinates…". In a panel this applies only to the photo you clicked. In the panel the menu also offers "Show on map" and opens from the keyboard with the `Menu` key or `Shift+F10`.

If a marker stands for several photos, the context menu also offers "Show group photos…".

## Messages

Warnings and errors appear in the terminal, or in the system journal if the application was started from the desktop (`journalctl --user _COMM=geotagging`). `G_MESSAGES_DEBUG=all` also shows the detailed messages about photo metadata.

## Known issues

* A screen reader cannot perceive the map tiles themselves. Whether the names of markers and photos are read well has not been checked with a screen reader yet.

* The compass directions in coordinates (N, S, E, W) are not translated.
