// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use glib::clone;
use gtk::{gdk, gio, glib, pango};

use crate::i18n::{ntr_f, tr, tr_f};
use crate::folder_tree::{self, file_of, row_at};
use crate::photo::{self, Photo, SortOrder};
use crate::settings::{Folders, Settings};
use crate::photo_object::PhotoObject;
use crate::photo_viewer;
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
    /// The counter in the footer.
    pub count_label: gtk::Label,
    /// Whoever wants to be informed when a photo is activated (the map).
    activated: Rc<RefCell<Option<Rc<dyn Fn(&PhotoObject)>>>>,
    /// Asked to remove the position of photos (after a confirmation).
    remove: Rc<RefCell<Option<Rc<dyn Fn(Vec<PhotoObject>)>>>>,
    /// Shows another root and folder, see `open`.
    open: Rc<dyn Fn(PathBuf, PathBuf)>,
    sorter: gtk::CustomSorter,
}

impl PhotoPanel {
    /// Called when a photo with a position is activated: double click or `Enter`.
    /// A single click only selects. Without a position the panel opens the large
    /// view itself, there is nothing to show on the map.
    pub fn connect_photo_activated(&self, callback: impl Fn(&PhotoObject) + 'static) {
        *self.activated.borrow_mut() = Some(Rc::new(callback));
    }

    /// Makes `root` the root of the folder tree and shows the photos of `folder`.
    pub fn opener(&self) -> Rc<dyn Fn(PathBuf, PathBuf)> {
        Rc::clone(&self.open)
    }

    /// The sorter has to be told when photos got or lost a position.
    pub fn sorter(&self) -> gtk::CustomSorter {
        self.sorter.clone()
    }

    /// Called when "Remove coordinates…" is chosen in the context menu.
    pub fn connect_remove_requested(&self, callback: impl Fn(Vec<PhotoObject>) + 'static) {
        *self.remove.borrow_mut() = Some(Rc::new(callback));
    }
}

/// The selected photos.
pub fn selected(selection: &gtk::MultiSelection) -> Vec<PhotoObject> {
    // Index loop for the same reason as in `PhotoMap::update_photos`.
    (0..selection.n_items())
        .filter(|&i| selection.is_selected(i))
        .filter_map(|i| selection.item(i).and_downcast::<PhotoObject>())
        .collect()
}

/// Shows "38 photos, 24 with GPS" for the photos in the store.
pub fn update_counter(label: &gtk::Label, store: &gio::ListStore) {
    let total = store.n_items();
    let with_gps = (0..total)
        .filter_map(|i| store.item(i).and_downcast::<PhotoObject>())
        .filter(|photo| photo.photo().gps.is_some())
        .count();
    label.set_text(&ntr_f(
        "{total} photo, {with_gps} with GPS",
        "{total} photos, {with_gps} with GPS",
        total,
        &[
            ("total", &total.to_string()),
            ("with_gps", &with_gps.to_string()),
        ],
    ));
}

/// What the context menu of the grid needs.
#[derive(Clone)]
struct MenuContext {
    /// The widget the menu is attached to. It has to be a plain container such as a
    /// `Box`: a `GridView` or `ScrolledWindow` as parent squeezes the menu. Weak,
    /// because it contains the grid and therefore this context (cycle).
    host: glib::WeakRef<gtk::Box>,
    selection: gtk::MultiSelection,
    activated: Rc<RefCell<Option<Rc<dyn Fn(&PhotoObject)>>>>,
    remove: Rc<RefCell<Option<Rc<dyn Fn(Vec<PhotoObject>)>>>>,
}

impl MenuContext {
    /// Which photos does a menu opened on the photo at `position` act on? Only on
    /// that one. With `Ctrl` on the whole selection, wherever one clicks: removing
    /// many positions at once should not happen by accident. A photo outside the
    /// selection becomes the selection, unless `Ctrl` is used on an existing one.
    fn targets(&self, position: u32, ctrl: bool) -> Vec<PhotoObject> {
        if ctrl && !selected(&self.selection).is_empty() {
            return selected(&self.selection);
        }
        if !self.selection.is_selected(position) {
            self.selection.select_item(position, true);
        }
        self.selection
            .item(position)
            .and_downcast::<PhotoObject>()
            .into_iter()
            .collect()
    }

    /// Which photos does dragging the photo at `position` take along? The whole
    /// selection if it is part of it, else only that one (as in file managers).
    fn dragged(&self, position: u32) -> Vec<PhotoObject> {
        if self.selection.is_selected(position) {
            return selected(&self.selection);
        }
        self.selection
            .item(position)
            .and_downcast::<PhotoObject>()
            .into_iter()
            .collect()
    }

    /// Photos can be dragged from a cell onto a marker of the map.
    fn attach_drag(&self, cell: &gtk::Box, item: &gtk::ListItem) {
        let source = gtk::DragSource::builder()
            .actions(gdk::DragAction::COPY)
            .build();
        let context = self.clone();
        // What is dragged, remembered for the icon.
        let count = Rc::new(Cell::new(0));
        source.connect_prepare(clone!(
            #[weak]
            item,
            #[strong]
            count,
            #[upgrade_or]
            None,
            move |_, _, _| {
                let photos = context.dragged(item.position());
                count.set(photos.len());
                let list = photo_viewer::list_of(&photos);
                // A value of a Rust type: only this app can receive it.
                (!photos.is_empty())
                    .then(|| gdk::ContentProvider::for_value(&list.to_value()))
            }
        ));
        source.connect_drag_begin(clone!(
            #[weak]
            item,
            move |_, drag| {
                let Some((picture, _, _)) = cell_widgets(&item) else {
                    return;
                };
                // Under the pointer: a small thumbnail and, for several, the number.
                let icon = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .build();
                let image = picture.paintable().map_or_else(
                    || gtk::Image::from_icon_name("image-x-generic-symbolic"),
                    |paintable| gtk::Image::from_paintable(Some(&paintable)),
                );
                image.set_pixel_size(64);
                icon.append(&image);
                if count.get() > 1 {
                    icon.append(&gtk::Label::new(Some(&count.get().to_string())));
                }
                if let Ok(window) = gtk::DragIcon::for_drag(drag).downcast::<gtk::DragIcon>() {
                    window.set_child(Some(&icon));
                }
            }
        ));
        cell.add_controller(source);
    }

    /// Context menu at (x, y) of `host`. `clicked` is the photo under the pointer,
    /// `targets` are the photos "Remove coordinates…" acts on.
    fn show(
        &self,
        host: &gtk::Box,
        x: f64,
        y: f64,
        clicked: PhotoObject,
        targets: Vec<PhotoObject>,
    ) {
        let with_gps: Vec<PhotoObject> = targets
            .into_iter()
            .filter(|photo| photo.photo().gps.is_some())
            .collect();

        let menu = gio::Menu::new();
        // The entry of the double click comes first. What a double click does depends
        // on whether the photo has a position.
        if clicked.photo().gps.is_some() {
            menu.append(Some(&tr("Show on map (double click)")), Some("ctx.show"));
            menu.append(Some(&tr("View large")), Some("ctx.view"));
        } else {
            menu.append(Some(&tr("View large (double click)")), Some("ctx.view"));
        }
        menu.append(Some(&tr("Open externally…")), Some("ctx.external"));
        // A section of its own separates the destructive entry.
        let danger = gio::Menu::new();
        danger.append(Some(&remove_label(with_gps.len())), Some("ctx.remove"));
        menu.append_section(None, &danger);

        // Both act on the clicked photo only.
        let view = gio::SimpleAction::new("view", None);
        let photo = clicked.clone();
        let photos = self.selection.clone();
        view.connect_activate(move |_, _| photo_viewer::show(&photo, &photos));
        let external = gio::SimpleAction::new("external", None);
        let photo = clicked.clone();
        let parent = ObjectExt::downgrade(host); // weak: the menu hangs on the host
        external.connect_activate(move |_, _| {
            if let Some(parent) = parent.upgrade() {
                photo_viewer::open_externally(&parent, &photo.photo().path);
            }
        });
        let show = gio::SimpleAction::new("show", None);
        let activated = self.activated.borrow().clone();
        show.connect_activate(move |_, _| {
            if let Some(activated) = &activated {
                activated(&clicked);
            }
        });
        let remove = gio::SimpleAction::new("remove", None);
        remove.set_enabled(!with_gps.is_empty());
        let request = self.remove.borrow().clone();
        remove.connect_activate(move |_, _| {
            if let Some(request) = &request {
                request(with_gps.clone());
            }
        });
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&show);
        actions.add_action(&view);
        actions.add_action(&external);
        actions.add_action(&remove);

        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.insert_action_group("ctx", Some(&actions));
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.set_parent(host);
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
    }

    /// Right click on a cell of the grid.
    fn attach(&self, cell: &gtk::Box, item: &gtk::ListItem) {
        let gesture = gtk::GestureClick::builder().button(3).build();
        let context = self.clone();
        gesture.connect_pressed(clone!(
            #[weak]
            item,
            move |gesture, _, x, y| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                let Some(cell) = gesture.widget() else {
                    return;
                };
                let Some(host) = context.host.upgrade() else {
                    return;
                };
                let Some(photo) = item.item().and_downcast::<PhotoObject>() else {
                    return;
                };
                let Some(point) =
                    cell.compute_point(&host, &gtk::graphene::Point::new(x as f32, y as f32))
                else {
                    return;
                };
                let ctrl = gesture
                    .current_event_state()
                    .contains(gdk::ModifierType::CONTROL_MASK);
                let targets = context.targets(item.position(), ctrl);
                context.show(
                    &host,
                    f64::from(point.x()),
                    f64::from(point.y()),
                    photo,
                    targets,
                );
            }
        ));
        cell.add_controller(gesture);
    }

    /// The same menu from the keyboard (`Menu` key or `Shift+F10`), for the
    /// selected photos.
    fn attach_keys(&self, grid: &gtk::GridView) {
        let keys = gtk::EventControllerKey::new();
        let context = self.clone();
        keys.connect_key_pressed(move |keys, key, _, state| {
            let wanted = key == gdk::Key::Menu
                || (key == gdk::Key::F10 && state.contains(gdk::ModifierType::SHIFT_MASK));
            let (Some(grid), Some(host)) =
                (keys.widget().filter(|_| wanted), context.host.upgrade())
            else {
                return glib::Propagation::Proceed;
            };
            let targets = selected(&context.selection);
            let Some(first) = targets.first().cloned() else {
                return glib::Propagation::Proceed;
            };
            // Next to the focused cell, otherwise in the middle of the grid.
            let (x, y) = grid
                .focus_child()
                .and_then(|child| child.compute_bounds(&host))
                .map_or(
                    (f64::from(host.width()) / 2.0, f64::from(host.height()) / 2.0),
                    |bounds| (f64::from(bounds.center().x()), f64::from(bounds.center().y())),
                );
            context.show(&host, x, y, first, targets);
            glib::Propagation::Stop
        });
        grid.add_controller(keys);
    }
}

/// Text of the menu entry that removes the position of `count` photos.
pub fn remove_label(count: usize) -> String {
    let text = if count > 1 {
        ntr_f(
            "Remove coordinates… ({n} photo)",
            "Remove coordinates… ({n} photos)",
            count as u32,
            &[("n", &count.to_string())],
        )
    } else {
        tr("Remove coordinates…")
    };
    format!("⚠ {text}")
}

/// The button in the footer that chooses the sort order.
fn sort_button(
    index: usize,
    settings: &Rc<Settings>,
    order: &Rc<Cell<SortOrder>>,
    sorter: &gtk::CustomSorter,
) -> gtk::MenuButton {
    let menu = gio::Menu::new();
    for choice in SortOrder::ALL {
        let label = match choice {
            SortOrder::Name => tr("Name"),
            SortOrder::Date => tr("Date taken"),
            SortOrder::WithoutGpsFirst => tr("Without coordinates first"),
            SortOrder::WithGpsFirst => tr("With coordinates first"),
        };
        menu.append(Some(&label), Some(&format!("sort.order::{}", choice.key())));
    }

    // An action with a state: GTK draws the entries as radio buttons.
    let action = gio::SimpleAction::new_stateful(
        "order",
        Some(glib::VariantTy::STRING),
        &order.get().key().to_variant(),
    );
    action.connect_activate(clone!(
        #[strong]
        settings,
        #[strong]
        order,
        #[weak]
        sorter,
        move |action, value| {
            let Some(key) = value.and_then(|v| v.str()) else {
                return;
            };
            action.set_state(&key.to_variant());
            order.set(SortOrder::from_key(key));
            sorter.changed(gtk::SorterChange::Different);
            settings.set_sort_order(index, order.get());
        }
    ));
    let actions = gio::SimpleActionGroup::new();
    actions.add_action(&action);

    let button = gtk::MenuButton::builder()
        .icon_name("view-sort-ascending-symbolic")
        .tooltip_text(tr("Sort photos"))
        .menu_model(&menu)
        .direction(gtk::ArrowType::Up)
        .build();
    button.insert_action_group("sort", Some(&actions));
    button
}

/// There is no panel class of its own: a function that plugs widgets together is
/// enough for now.
///
/// `index` is the number of the panel (0 = left, 1 = right). It determines the
/// color from the settings.
pub fn photo_panel(index: usize, settings: &Rc<Settings>) -> PhotoPanel {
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
    // The remembered root, if it is still there (a drive may be missing).
    let remembered = settings.folders(index);
    let root = remembered.root.clone().filter(|root| root.is_dir());
    let root_path = Rc::new(RefCell::new(root.clone().unwrap_or_else(default_root)));
    // The folder whose photos are shown.
    let current_folder: Rc<RefCell<Option<PathBuf>>> = Rc::default();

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
        .factory(&folder_tree::row_factory(&current_folder))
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

    folder_tree::set_root(&tree_view, &root_row_label, &root_path.borrow());
    // Opening the dropdown shows where one is.
    popover.connect_show(clone!(
        #[weak]
        tree_view,
        #[strong]
        current_folder,
        #[strong]
        root_path,
        move |_| {
            // A new factory redraws the rows: another one may be bold now.
            tree_view.set_factory(Some(&folder_tree::row_factory(&current_folder)));
            let current = current_folder.borrow().clone();
            if let Some(current) = current.filter(|c| *c != *root_path.borrow()) {
                folder_tree::reveal(&tree_view, current);
            }
        }
    ));

    let top: gtk::Box = gtk::Box::builder().spacing(6).build();
    top.add_css_class("toolbar");
    // Colored line below the header bar: shows which color the panel belongs to.
    top.add_css_class(&format!("panel-accent-{index}"));
    top.append(&root_button);
    top.append(&folder_button);

    // --- Middle: grid ---
    // Between the data and the selection sits the sorting:
    //   ListStore -> SortListModel -> MultiSelection (Ctrl/Shift)
    let order = Rc::new(Cell::new(settings.sort_order(index)));
    let sorter = gtk::CustomSorter::new(clone!(
        #[strong]
        order,
        move |a, b| {
            match (a.downcast_ref::<PhotoObject>(), b.downcast_ref::<PhotoObject>()) {
                (Some(a), Some(b)) => order.get().compare(&a.photo(), &b.photo()).into(),
                _ => gtk::Ordering::Equal,
            }
        }
    ));
    let sorted = gtk::SortListModel::new(Some(store.clone()), Some(sorter.clone()));
    let selection = gtk::MultiSelection::new(Some(sorted));
    let activated: Rc<RefCell<Option<Rc<dyn Fn(&PhotoObject)>>>> = Rc::default();
    let remove: Rc<RefCell<Option<Rc<dyn Fn(Vec<PhotoObject>)>>>> = Rc::default();
    // Contains the grid; the context menu is attached to it.
    let menu_host = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    let context = MenuContext {
        host: ObjectExt::downgrade(&menu_host),
        selection: selection.clone(),
        activated: Rc::clone(&activated),
        remove: Rc::clone(&remove),
    };
    let grid = gtk::GridView::builder()
        .model(&selection)
        .factory(&thumbnail_factory(&zoom, &context))
        .max_columns(12)
        .build();
    context.attach_keys(&grid);
    // The GridView emits "activate" on a double click and on `Enter`, so the
    // keyboard works without extra code.
    grid.connect_activate(clone!(
        #[strong]
        activated,
        move |grid, position| {
            let photo = grid
                .model()
                .and_then(|model| model.item(position))
                .and_downcast::<PhotoObject>();
            let Some(photo) = photo else {
                return;
            };
            if photo.photo().gps.is_none() {
                if let Some(model) = grid.model() {
                    photo_viewer::show(&photo, &model);
                }
                return;
            }
            // Copy the function first and call it afterwards, so that the RefCell is not
            // locked while foreign code runs.
            let callback = activated.borrow().clone();
            if let Some(callback) = callback {
                callback(&photo);
            }
        }
    ));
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
    bottom.append(&sort_button(index, settings, &order, &sorter));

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
        #[strong]
        current_folder,
        #[strong]
        root_path,
        #[strong]
        settings,
        move |path: &Path| {
            popover.popdown();
            *current_folder.borrow_mut() = Some(path.to_path_buf());
            settings.set_folders(
                index,
                Folders {
                    root: Some(root_path.borrow().clone()),
                    current: Some(path.to_path_buf()),
                },
            );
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
                // Move it to the top, so that the subfolders are visible.
                folder_tree::reveal(view, path);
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

    // Used by the preferences and to restore the last session.
    let open: Rc<dyn Fn(PathBuf, PathBuf)> = Rc::new(clone!(
        #[strong]
        open_folder,
        #[strong]
        root_path,
        #[weak]
        tree_view,
        #[weak]
        root_row_label,
        move |root: PathBuf, folder: PathBuf| {
            if *root_path.borrow() != root {
                folder_tree::set_root(&tree_view, &root_row_label, &root);
                *root_path.borrow_mut() = root;
            }
            open_folder(&folder);
        }
    ));
    if let (Some(root), Some(folder)) = (root, remembered.current.filter(|f| f.is_dir())) {
        open(root, folder);
    }

    let view = adw::ToolbarView::new();
    view.add_top_bar(&top);
    view.add_bottom_bar(&bottom);
    menu_host.append(&scroller);
    view.set_content(Some(&menu_host));

    // `store` is moved here. That works because no reference to it is alive any
    // more: the closures above have their own copies (`#[strong]`).
    PhotoPanel {
        widget: view,
        store,
        selection,
        activated,
        remove,
        open,
        sorter,
        count_label,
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

        folder_tree::set_root(&tree_view, &root_row_label, &path);
        // `*`: replace the contents of the RefCell. Before opening, which saves it.
        *root_path.borrow_mut() = path.clone();
        open_folder(&path);
    });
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
            update_counter(&count_label, &store);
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
    context: &MenuContext,
) -> gtk::SignalListItemFactory {
    install_panel_css();
    let factory = gtk::SignalListItemFactory::new();
    let zoom = zoom.clone();
    let context = context.clone();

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

        // What a screen reader says: the name, and whether there are coordinates. The
        // symbol shows and hides with `has-gps`, so it tells when to update.
        badge.connect_visible_notify(clone!(
            #[weak]
            item,
            move |badge| name_item(&item, badge.is_visible())
        ));
        context.attach(&cell, item);
        context.attach_drag(&cell, item);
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
        name_item(item, photo.gps.is_some());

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

/// Sets what a screen reader says for a cell of the grid.
fn name_item(item: &gtk::ListItem, has_gps: bool) {
    let Some(photo) = item.item().and_downcast::<PhotoObject>() else {
        return;
    };
    let name = photo.photo().file_name();
    let position = if has_gps {
        tr("Has GPS data")
    } else {
        tr("no coordinates")
    };
    item.set_accessible_label(&format!("{name}, {position}"));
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

/// Which photos the context menu acts on. Needs GTK, therefore it is called from
/// the single GTK test in `map_view`.
#[cfg(test)]
pub fn check_menu_targets() {
    let store = gio::ListStore::new::<PhotoObject>();
    for name in ["a.jpg", "b.jpg", "c.jpg", "d.jpg"] {
        store.append(&PhotoObject::new(Photo {
            path: PathBuf::from(name),
            taken: None,
            gps: None,
            size: None,
        }));
    }
    let context = MenuContext {
        host: glib::WeakRef::new(),
        selection: gtk::MultiSelection::new(Some(store)),
        activated: Rc::default(),
        remove: Rc::default(),
    };
    let names = |photos: Vec<PhotoObject>| {
        photos
            .iter()
            .map(|p| p.photo().file_name())
            .collect::<Vec<_>>()
    };

    // Dragging an unselected photo takes only that one and selects nothing.
    assert_eq!(names(context.dragged(1)), ["b.jpg"]);
    assert!(selected(&context.selection).is_empty());

    // Nothing selected: the clicked photo becomes the selection, with Ctrl too.
    assert_eq!(names(context.targets(1, true)), ["b.jpg"]);
    // A plain right click inside a selection: only that photo, the selection stays.
    context.selection.select_item(2, false);
    assert_eq!(names(context.targets(2, false)), ["c.jpg"]);
    assert_eq!(names(selected(&context.selection)), ["b.jpg", "c.jpg"]);
    // Dragging a selected photo takes the whole selection along.
    assert_eq!(names(context.dragged(2)), ["b.jpg", "c.jpg"]);
    assert_eq!(names(context.dragged(0)), ["a.jpg"]);
    // With Ctrl: the whole selection, inside it and outside.
    assert_eq!(names(context.targets(2, true)), ["b.jpg", "c.jpg"]);
    assert_eq!(names(context.targets(3, true)), ["b.jpg", "c.jpg"]);
    // Without Ctrl outside the selection: only that photo.
    assert_eq!(names(context.targets(3, false)), ["d.jpg"]);
}
