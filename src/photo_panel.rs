// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use glib::clone;
use gtk::{gdk, gio, glib, pango};

use crate::i18n::{ntr_f, tr, tr_f};
use crate::photo::{self, Photo};
use crate::photo_object::PhotoObject;
use crate::thumbnails;

/// Builds a complete photo panel: header bar (choose folder), thumbnail grid,
/// footer (zoom and counter).
///
/// The result has two parts: the widget to embed and the data model the map can
/// observe.
pub struct PhotoPanel {
    pub widget: adw::ToolbarView,
    pub store: gio::ListStore,
    /// The selection in the grid (multiple selection). The map queries it when
    /// coordinates are to be applied.
    pub selection: gtk::MultiSelection,
    /// Whoever wants to be informed about clicks on a photo (the map).
    clicked: Rc<RefCell<Option<Rc<dyn Fn(&PhotoObject)>>>>,
}

impl PhotoPanel {
    /// Called when a photo in the grid is clicked. Selection keeps working as usual.
    pub fn connect_photo_clicked(&self, callback: impl Fn(&PhotoObject) + 'static) {
        *self.clicked.borrow_mut() = Some(Rc::new(callback));
    }
}

/// The selected photos that have no GPS data yet. Only they are targets for
/// "apply coordinates".
pub fn selected_without_gps(selection: &gtk::MultiSelection) -> Vec<PhotoObject> {
    // Index loop for the same reason as in `PhotoMap::update_photos`.
    (0..selection.n_items())
        .filter(|&i| selection.is_selected(i))
        .filter_map(|i| selection.item(i).and_downcast::<PhotoObject>())
        .filter(|photo| photo.photo().gps.is_none())
        .collect()
}

/// There is no panel class of its own: a function that plugs widgets together is
/// enough for now.
///
/// `index` is the number of the panel (0 = left, 1 = right). It determines the
/// color from the settings.
pub fn photo_panel(index: usize) -> PhotoPanel {
    // The data model: a list of PhotoObjects. The GridView looks at it.
    let store = gio::ListStore::new::<PhotoObject>();

    // The zoom: value, minimum, maximum, step, page step, page size. An Adjustment
    // is a value with notification; slider and thumbnails all hang on it.
    let zoom = gtk::Adjustment::new(128.0, 64.0, 256.0, 8.0, 32.0, 0.0);

    // --- Root folder ---
    // `Rc<RefCell<PathBuf>>` is Rust's answer to "an object that several places
    // know AND may change":
    //   Rc      = reference counter, several owners (single thread only!)
    //   RefCell = mutation through `&` allowed, checked at run time
    let root_path = Rc::new(RefCell::new(default_root()));

    // --- Header bar ---
    // Left: an icon button chooses the root. Right: name of the current folder, a
    // click opens the subfolder tree.
    let root_button = gtk::Button::builder()
        .icon_name("folder-open-symbolic")
        .tooltip_text(tr("Choose root folder…"))
        .build();

    let folder_label = gtk::Label::builder()
        .label(tr("Choose folder"))
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::End)
        .build();
    let folder_content = gtk::Box::builder().spacing(6).build();
    folder_content.append(&folder_label);
    folder_content.append(&gtk::Image::from_icon_name("pan-down-symbolic"));

    // The popover: the root itself at the top, the tree of its subfolders below.
    let root_row_label = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(pango::EllipsizeMode::End)
        .build();
    let root_row = gtk::Button::builder().child(&root_row_label).build();
    root_row.add_css_class("flat");

    let tree_view = gtk::ListView::builder()
        .factory(&folder_row_factory())
        .single_click_activate(true)
        .build();
    tree_view.add_css_class("navigation-sidebar");
    let tree_scroller = gtk::ScrolledWindow::builder()
        .child(&tree_view)
        .min_content_width(300)
        .min_content_height(340)
        .build();

    let popover_content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .build();
    popover_content.append(&root_row);
    popover_content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    popover_content.append(&tree_scroller);
    let popover = gtk::Popover::builder().child(&popover_content).build();

    let folder_button = gtk::MenuButton::builder()
        .child(&folder_content)
        .popover(&popover)
        .hexpand(true)
        .build();
    folder_button.add_css_class("flat");

    set_root(&tree_view, &root_row_label, &root_path.borrow());

    let top: gtk::Box = gtk::Box::builder().spacing(6).build();
    top.add_css_class("toolbar");
    // Colored line below the header bar: shows which color the panel belongs to.
    top.add_css_class(&format!("panel-accent-{index}"));
    top.append(&root_button);
    top.append(&folder_button);

    // --- Middle: grid ---
    // MultiSelection: allows selecting several items (Ctrl/Shift).
    let selection = gtk::MultiSelection::new(Some(store.clone()));
    let clicked: Rc<RefCell<Option<Rc<dyn Fn(&PhotoObject)>>>> = Rc::default();
    let grid = gtk::GridView::builder()
        .model(&selection)
        .factory(&thumbnail_factory(&zoom, &clicked))
        .max_columns(12)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .child(&grid)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();

    // --- Footer ---
    let zoom_scale = gtk::Scale::new(gtk::Orientation::Horizontal, Some(&zoom));
    zoom_scale.set_hexpand(true);
    zoom_scale.set_draw_value(false);
    let count_label = gtk::Label::new(None);
    count_label.add_css_class("dim-label");
    let bottom = gtk::Box::builder().spacing(6).build();
    bottom.add_css_class("toolbar");
    bottom.append(&gtk::Image::from_icon_name("zoom-in-symbolic"));
    bottom.append(&zoom_scale);
    bottom.append(&count_label);

    // --- Wiring ---
    // `clone!` is a macro that copies the variables for the closure.
    //   #[strong] = a real copy of the reference (keeps the object alive)
    //   #[weak]   = weak reference: breaks reference cycles
    //
    // Why weak for the labels? The button lives in the same widget tree as the
    // labels. If the closure (in the button) held them strongly, button and labels
    // would keep each other alive and never be freed. That is a memory leak the
    // compiler does NOT prevent. The store does not know the button, so `strong` is
    // fine there.
    //
    // "Open folder" is needed in several places (tree, root row, root dialog). We
    // build the closure once and share it:
    // `Rc<dyn Fn(&Path)>` = shared function that takes a path.
    let load_generation = Rc::new(Cell::new(0u32));
    let open_folder: Rc<dyn Fn(&Path)> = Rc::new(clone!(
        #[strong]
        store,
        #[strong(rename_to = generation)]
        load_generation,
        #[weak]
        folder_label,
        #[weak]
        count_label,
        #[weak]
        popover,
        move |path: &Path| {
            popover.popdown();
            load_folder(
                path,
                &store,
                &folder_label,
                &count_label,
                &generation,
                index,
            );
        }
    ));

    // A click on an entry in the tree:
    //   - folder without subfolders          -> load the photos right away
    //   - folder with subfolders, collapsed  -> expand
    //   - folder with subfolders, expanded   -> load the photos
    // The expanded state doubles as the memory: the first click expands, the second
    // loads. This also works if the folder was opened with the arrow before.
    tree_view.connect_activate(clone!(
        #[strong]
        open_folder,
        move |view, position| {
            let Some(row) = row_at(view, position) else {
                return;
            };
            let Some(path) = file_of(&row).and_then(|file| file.path()) else {
                return;
            };

            if row.is_expanded() || !photo::has_subfolders(&path) {
                open_folder(&path);
            } else {
                row.set_expanded(true);
            }
        }
    ));

    // A click on the root row at the top of the popover.
    root_row.connect_clicked(clone!(
        #[strong]
        open_folder,
        #[strong]
        root_path,
        move |_| {
            // Copy first, then release: `borrow()` locks the RefCell while the result
            // lives. Long locks are a source of errors.
            let path = root_path.borrow().clone();
            open_folder(&path);
        }
    ));

    // Icon button: choose a new root.
    root_button.connect_clicked(clone!(
        #[strong]
        open_folder,
        #[strong]
        root_path,
        #[weak]
        tree_view,
        #[weak]
        root_row_label,
        move |button| choose_root(
            button,
            &root_path,
            &tree_view,
            &root_row_label,
            &open_folder
        )
    ));

    let view = adw::ToolbarView::new();
    view.add_top_bar(&top);
    view.add_bottom_bar(&bottom);
    view.set_content(Some(&scroller));

    // `store` is moved here. That works because no reference to it is alive any
    // more: the closures above have their own copies (`#[strong]`).
    PhotoPanel {
        widget: view,
        store,
        selection,
        clicked,
    }
}

/// Default root: the user's "Pictures" folder. `user_special_dir` asks the system
/// and therefore also knows localized names. Without a result we take the home
/// directory.
fn default_root() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Pictures).unwrap_or_else(glib::home_dir)
}

/// Opens the dialog for a new root, rebuilds the tree and loads the root itself
/// as a folder.
fn choose_root(
    button: &gtk::Button,
    root_path: &Rc<RefCell<PathBuf>>,
    tree_view: &gtk::ListView,
    root_row_label: &gtk::Label,
    open_folder: &Rc<dyn Fn(&Path)>,
) {
    // The window the button sits in (the parent of the dialog). `root()` returns an
    // `Option<Root>`; `and_downcast` converts to the wanted type if it fits.
    let parent = button.root().and_downcast::<gtk::Window>();

    let dialog = gtk::FileDialog::builder()
        .title(tr("Choose root folder"))
        .initial_folder(&gio::File::for_path(&*root_path.borrow()))
        .build();

    // The dialog calls us later (asynchronously), hence `move` and own copies: the
    // closure outlives this function. `Rc::clone` only copies the counter, not the
    // contents.
    let root_path = Rc::clone(root_path);
    let tree_view = tree_view.clone();
    let root_row_label = root_row_label.clone();
    let open_folder = Rc::clone(open_folder);

    dialog.select_folder(parent.as_ref(), gio::Cancellable::NONE, move |result| {
        // `Err` usually means the user cancelled. Do nothing then.
        let Ok(folder) = result else { return };
        let Some(path) = folder.path() else { return };

        set_root(&tree_view, &root_row_label, &path);
        open_folder(&path);
        *root_path.borrow_mut() = path; // `*`: replace the contents of the RefCell
    });
}

/// Builds the subfolder tree for a new root and attaches it to the ListView.
fn set_root(tree_view: &gtk::ListView, root_row_label: &gtk::Label, root: &Path) {
    let root_file = gio::File::for_path(root);

    // TreeListModel turns a flat list into an expandable tree. The closure receives
    // an entry and returns its children, but only when it is expanded (lazy). That
    // is why it stays fast even with thousands of folders.
    let tree = gtk::TreeListModel::new(
        directory_model(&root_file),
        false, // passthrough: no, we want to see the TreeListRows
        false, // autoexpand: no
        |item| {
            let info = item.downcast_ref::<gio::FileInfo>()?;
            let file = info
                .attribute_object("standard::file")
                .and_downcast::<gio::File>()?;
            Some(directory_model(&file))
        },
    );

    // NoSelection: nothing stays highlighted, a click only triggers "activate".
    tree_view.set_model(Some(&gtk::NoSelection::new(Some(tree))));

    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string());
    root_row_label.set_text(&name);
}

/// The subfolders of a folder as a list model: sorted, without hidden folders and
/// without files. It is a pipeline of three models, each looking at the previous
/// one:
///   DirectoryList (loads asynchronously) -> filter -> sorting
fn directory_model(dir: &gio::File) -> gio::ListModel {
    let list = gtk::DirectoryList::new(
        Some("standard::name,standard::display-name,standard::type,standard::is-hidden"),
        Some(dir),
    );

    let only_visible_dirs = gtk::CustomFilter::new(|item| {
        item.downcast_ref::<gio::FileInfo>()
            .is_some_and(|info| info.file_type() == gio::FileType::Directory && !info.is_hidden())
    });
    let filtered = gtk::FilterListModel::new(Some(list), Some(only_visible_dirs));

    let by_name = gtk::CustomSorter::new(|a, b| {
        let name = |obj: &glib::Object| {
            obj.downcast_ref::<gio::FileInfo>()
                .map(|info| info.display_name().to_lowercase())
                .unwrap_or_default()
        };
        name(a).cmp(&name(b)).into() // std::cmp::Ordering -> gtk::Ordering
    });

    gtk::SortListModel::new(Some(filtered), Some(by_name)).upcast()
}

/// Turns a click (position in the list) into the clicked row of the tree.
fn row_at(view: &gtk::ListView, position: u32) -> Option<gtk::TreeListRow> {
    // Every step can fail; `?` then returns `None`.
    view.model()?
        .item(position)
        .and_downcast::<gtk::TreeListRow>()
}

/// The folder behind a row of the tree.
fn file_of(row: &gtk::TreeListRow) -> Option<gio::File> {
    let info = row.item().and_downcast::<gio::FileInfo>()?;
    info.attribute_object("standard::file")
        .and_downcast::<gio::File>()
}

/// What a row in the tree looks like: expander arrow plus folder name.
fn folder_row_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();

    factory.connect_setup(|_, item| {
        let item = item
            .downcast_ref::<gtk::ListItem>()
            .expect("entry is a ListItem");
        let label = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        let expander = gtk::TreeExpander::new();
        expander.set_child(Some(&label));
        item.set_child(Some(&expander));
    });

    factory.connect_bind(|_, item| {
        let item = item
            .downcast_ref::<gtk::ListItem>()
            .expect("entry is a ListItem");
        let Some(row) = item.item().and_downcast::<gtk::TreeListRow>() else {
            return;
        };
        let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else {
            return;
        };
        // The expander takes care of indentation and arrow itself.
        expander.set_list_row(Some(&row));

        let name = row
            .item()
            .and_downcast::<gio::FileInfo>()
            .map(|info| info.display_name().to_string())
            .unwrap_or_default();
        if let Some(label) = expander.child().and_downcast::<gtk::Label>() {
            label.set_text(&name);
        }
    });

    factory
}

/// This many files are read per chunk in the background. After every chunk the
/// photos appear in the panel and the counter goes up.
const LOAD_CHUNK: usize = 40;

/// Loads the folder in the background without blocking the UI.
///
/// The work is split:
///   - Reading files and parsing EXIF happens in threads (`spawn_blocking`).
///     `Photo` is a plain data object and may therefore move between threads
///     (the trait for that is called `Send`).
///   - `PhotoObject` is a GObject and may ONLY be touched in the UI thread. It
///     is therefore built from the `Photo` here in the UI thread.
/// `spawn_future_local` runs the `async` block in the UI thread. At every
/// `.await` it yields control (the UI keeps running) and continues once the
/// result is there.
fn load_folder(
    path: &Path,
    store: &gio::ListStore,
    folder_label: &gtk::Label,
    count_label: &gtk::Label,
    generation: &Rc<Cell<u32>>,
    panel: usize,
) {
    // If another folder is chosen while loading, the old load should stop. Every
    // load gets a number and checks after each `.await` whether it is still the
    // current one.
    let my_generation = generation.get() + 1;
    generation.set(my_generation);

    store.remove_all();
    folder_label.set_text(
        &path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    );
    count_label.set_text(&tr("Reading folder…"));

    let path = path.to_path_buf();
    glib::spawn_future_local(clone!(
        #[strong]
        store,
        #[weak]
        count_label,
        #[strong]
        generation,
        async move {
            // Result of `spawn_blocking`: `Result<T, Panic>`. The outer error means the
            // thread crashed, the inner one is our own.
            let listing = gio::spawn_blocking(move || photo::find_jpegs(&path)).await;
            let files = match listing {
                Ok(Ok(files)) => files,
                Ok(Err(e)) => {
                    count_label.set_text(&tr_f("Error: {error}", &[("error", &e.to_string())]));
                    return;
                }
                Err(_) => {
                    count_label.set_text(&tr("Error reading the folder"));
                    return;
                }
            };
            if generation.get() != my_generation {
                return;
            }

            let total = files.len();
            let mut loaded = 0;
            let mut with_gps = 0;
            for chunk in files.chunks(LOAD_CHUNK) {
                let chunk = chunk.to_vec();
                let Ok(photos) = gio::spawn_blocking(move || {
                    chunk.into_iter().map(Photo::load).collect::<Vec<_>>()
                })
                .await
                else {
                    count_label.set_text(&tr("Error reading the photos"));
                    return;
                };
                if generation.get() != my_generation {
                    return;
                }

                with_gps += photos.iter().filter(|p| p.gps.is_some()).count();
                loaded += photos.len();
                let objects: Vec<PhotoObject> = photos
                    .into_iter()
                    .map(|photo| {
                        let object = PhotoObject::new(photo);
                        object.set_panel(panel);
                        object
                    })
                    .collect();

                // Append at the end. (`store.extend()` would not work: the `Extend` trait wants
                // `&mut self`, we only have `&store`.)
                store.splice(store.n_items(), 0, &objects);

                if loaded < total {
                    count_label.set_text(&tr_f(
                        "Loading {loaded} of {total}…",
                        &[
                            ("loaded", &loaded.to_string()),
                            ("total", &total.to_string()),
                        ],
                    ));
                }
            }
            count_label.set_text(&ntr_f(
                "{total} photo, {with_gps} with GPS",
                "{total} photos, {with_gps} with GPS",
                total as u32,
                &[
                    ("total", &total.to_string()),
                    ("with_gps", &with_gps.to_string()),
                ],
            ));
        }
    ));
}

/// The factory tells the GridView what an entry looks like and how it is filled
/// with data. The GridView only creates as many cells as are visible and recycles
/// them while scrolling. Hence three phases:
///   setup  = build a cell ONCE
///   bind   = fill the cell with the data of a photo (happens often)
///   unbind = clean up before the cell gets another photo
fn thumbnail_factory(
    zoom: &gtk::Adjustment,
    clicked: &Rc<RefCell<Option<Rc<dyn Fn(&PhotoObject)>>>>,
) -> gtk::SignalListItemFactory {
    install_panel_css();
    let factory = gtk::SignalListItemFactory::new();
    let zoom = zoom.clone();
    let clicked = Rc::clone(clicked);

    factory.connect_setup(move |_, item| {
        let item = item
            .downcast_ref::<gtk::ListItem>()
            .expect("entry is a ListItem");

        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .css_classes(["photo-box"])
            .can_shrink(true)
            .build();
        let label = gtk::Label::builder()
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(1)
            .build();
        label.add_css_class("caption");

        let cell = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();

        // Blue symbol at the top right of the picture: "this photo has GPS data".
        // Photos without it still need some. Overlay = widgets on top of each other.
        let badge = gtk::Image::from_icon_name("mark-location-symbolic");
        badge.set_pixel_size(16);
        badge.set_halign(gtk::Align::End);
        badge.set_valign(gtk::Align::Start);
        badge.set_margin_top(4);
        badge.set_margin_end(4);
        badge.set_tooltip_text(Some(&tr("Has GPS data")));
        badge.add_css_class("gps-present");
        let overlay = gtk::Overlay::builder().child(&picture).build();
        overlay.add_overlay(&badge);

        cell.append(&overlay);
        cell.append(&label);

        // Zoom -> size of the picture. The zoom is an f64, the size an i32;
        // `transform_to` converts between them.
        for property in ["width-request", "height-request"] {
            zoom.bind_property("value", &picture, property)
                .transform_to(|_, value: f64| Some(value as i32))
                .sync_create()
                .build();
        }

        // A click reports the cell's photo to the map. The gesture does not claim the
        // event, so selection works as before. The cell holds the gesture, hence only a
        // weak reference to the ListItem (otherwise a cycle: item -> cell -> gesture ->
        // item).
        let click = gtk::GestureClick::new();
        click.connect_pressed(clone!(
            #[weak]
            item,
            #[strong]
            clicked,
            move |_, n_press, _, _| {
                if n_press != 1 {
                    return;
                }
                let Some(photo) = item.item().and_downcast::<PhotoObject>() else {
                    return;
                };
                // Copy the function first and call it afterwards, so that the RefCell is not
                // locked while foreign code runs.
                let callback = clicked.borrow().clone();
                if let Some(callback) = callback {
                    callback(&photo);
                }
            }
        ));
        cell.add_controller(click);

        item.set_child(Some(&cell));

        // The symbol is bound directly to the `has-gps` property of the displayed photo.
        // The expression "item -> has-gps" follows automatically when the cell gets
        // another photo and when the property changes (after writing coordinates). No
        // connecting and disconnecting needed.
        item.property_expression("item")
            .chain_property::<PhotoObject>("has-gps")
            .bind(&badge, "visible", Some(item));
    });

    factory.connect_bind(|_, item| {
        let item = item
            .downcast_ref::<gtk::ListItem>()
            .expect("entry is a ListItem");
        let Some(photo_object) = item.item().and_downcast::<PhotoObject>() else {
            return;
        };
        let Some((picture, label, _)) = cell_widgets(item) else {
            return;
        };

        let photo = photo_object.photo();
        label.set_text(&photo.file_name());

        // Until the thumbnail is there the cell stays empty (it may still carry the
        // picture of an earlier photo).
        picture.set_paintable(None::<&gdk::Paintable>);

        // Decoding runs in the background. By the time it is done the user may have
        // scrolled on and the cell shows another photo (GridView recycles cells). So the
        // callback checks whether the cell still belongs to this photo. It holds cell and
        // picture only weakly.
        let weak_item = ObjectExt::downgrade(item);
        let weak_picture = ObjectExt::downgrade(&picture);
        let expected = photo_object.clone();
        thumbnails::request(&photo.path, move |texture| {
            let (Some(item), Some(picture)) = (weak_item.upgrade(), weak_picture.upgrade()) else {
                return;
            };
            if item.item().as_ref() == Some(expected.upcast_ref::<glib::Object>()) {
                picture.set_paintable(texture.as_ref());
            }
        });
    });

    factory.connect_unbind(|_, item| {
        let item = item
            .downcast_ref::<gtk::ListItem>()
            .expect("entry is a ListItem");
        if let Some((picture, _, _)) = cell_widgets(item) {
            // Remove the old picture, otherwise it flashes briefly when recycled.
            picture.set_paintable(None::<&gdk::Paintable>);
        }
    });

    factory
}

/// Fetches picture, label and GPS symbol from the cell built in `setup`.
fn cell_widgets(item: &gtk::ListItem) -> Option<(gtk::Picture, gtk::Label, gtk::Image)> {
    let cell = item.child().and_downcast::<gtk::Box>()?;
    let overlay = cell.first_child().and_downcast::<gtk::Overlay>()?;
    let picture = overlay.child().and_downcast::<gtk::Picture>()?;
    // An Overlay has its main child first, then the widgets laid on top.
    let badge = overlay.last_child().and_downcast::<gtk::Image>()?;
    let label = overlay.next_sibling().and_downcast::<gtk::Label>()?;
    Some((picture, label, badge))
}

/// Look of the GPS symbol (CSS, see also `map_view::MARKER_CSS`).
fn install_panel_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(
        ".gps-present {
            background: #3584e4;
            color: white;
            padding: 3px;
            border-radius: 99px;
            box-shadow: 0 1px 3px rgba(0, 0, 0, 0.5);
        }
        .photo-box {
           background: alpha(currentColor, 0.08);
        }",
    );
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}
