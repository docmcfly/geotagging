// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! The tree of subfolders in the dropdown of a panel.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib, pango};

/// Builds the subfolder tree for a new root and attaches it to the ListView.
pub fn set_root(tree_view: &gtk::ListView, root_row_label: &gtk::Label, root: &Path) {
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
pub fn row_at(view: &gtk::ListView, position: u32) -> Option<gtk::TreeListRow> {
    // Every step can fail; `?` then returns `None`.
    view.model()?
        .item(position)
        .and_downcast::<gtk::TreeListRow>()
}

/// The folder behind a row of the tree.
pub fn file_of(row: &gtk::TreeListRow) -> Option<gio::File> {
    let info = row.item().and_downcast::<gio::FileInfo>()?;
    info.attribute_object("standard::file")
        .and_downcast::<gio::File>()
}

/// What a row in the tree looks like: expander arrow plus folder name. The folder
/// in `current` (the one the panel shows) is bold.
pub fn row_factory(current: &Rc<RefCell<Option<PathBuf>>>) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let current = Rc::clone(current);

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

    factory.connect_bind(move |_, item| {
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
            let shown = file_of(&row).and_then(|file| file.path());
            if shown.is_some() && shown == *current.borrow() {
                label.add_css_class("heading");
            } else {
                label.remove_css_class("heading");
            }
        }
    });

    factory
}

/// Expands the tree down to `target` and moves that folder to the top. Subfolders
/// are read in the background, therefore this looks again every few milliseconds
/// until the folder is there and the list has stopped growing.
pub fn reveal(view: &gtk::ListView, target: PathBuf) {
    let Some(model) = view.model() else {
        return;
    };
    let view = ObjectExt::downgrade(view);
    let mut tries = 0;
    let mut last_count = 0;
    let mut jumped_to_end = false;
    glib::timeout_add_local(Duration::from_millis(30), move || {
        tries += 1;
        let Some(view) = view.upgrade().filter(|v| v.model().as_ref() == Some(&model)) else {
            return glib::ControlFlow::Break; // gone, or another root meanwhile
        };
        let count = model.n_items();
        for position in 0..count {
            let Some(row) = row_at(&view, position) else {
                continue;
            };
            let Some(path) = file_of(&row).and_then(|file| file.path()) else {
                continue;
            };
            if path == target {
                let children_there = !row.is_expanded()
                    || row.children().is_some_and(|children| children.n_items() > 0);
                if children_there && count == last_count {
                    // `scroll_to` moves only as far as needed. Coming from the end of the
                    // list, the row therefore arrives at the top.
                    if !jumped_to_end {
                        jumped_to_end = true;
                        view.scroll_to(count - 1, gtk::ListScrollFlags::NONE, None);
                        return glib::ControlFlow::Continue;
                    }
                    view.scroll_to(position, gtk::ListScrollFlags::NONE, None);
                    return glib::ControlFlow::Break;
                }
            } else if target.starts_with(&path) && !row.is_expanded() {
                row.set_expanded(true);
                break; // the positions have changed
            }
        }
        last_count = model.n_items();
        if tries < 200 {
            glib::ControlFlow::Continue
        } else {
            glib::ControlFlow::Break
        }
    });
}

/// Revealing a deep folder in a real list. Needs GTK, therefore it is called from
/// the single GTK test in `map_view`.
#[cfg(test)]
pub fn check_reveal() {
    let root = std::env::temp_dir().join(format!("geotagging-tree-{}", std::process::id()));
    // Enough folders below the target that the list can scroll it to the top.
    for i in 0..60 {
        std::fs::create_dir_all(root.join(format!("a{i:02}"))).unwrap();
    }
    let target = root.join("a20").join("inner");
    std::fs::create_dir_all(&target).unwrap();
    for i in 0..20 {
        std::fs::create_dir_all(target.join(format!("x{i:02}"))).unwrap();
    }

    let current = Rc::new(RefCell::new(None));
    let view = gtk::ListView::builder()
        .factory(&row_factory(&current))
        .build();
    set_root(&view, &gtk::Label::new(None), &root);
    let scroller = gtk::ScrolledWindow::builder().child(&view).build();
    let window = gtk::Window::builder()
        .default_width(300)
        .default_height(300)
        .child(&scroller)
        .build();
    window.present();

    reveal(&view, target.clone());
    let context = glib::MainContext::default();
    // Where the row of the target really is, measured from the top of the list.
    fn label_of(widget: &gtk::Widget, text: &str) -> Option<gtk::Widget> {
        if widget
            .downcast_ref::<gtk::Label>()
            .is_some_and(|label| label.text() == text)
        {
            return Some(widget.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(found) = label_of(&current, text) {
                return Some(found);
            }
            child = current.next_sibling();
        }
        None
    }
    let offset = || {
        let label = label_of(view.upcast_ref(), "inner")?;
        Some(label.compute_bounds(&scroller)?.y())
    };
    // The top row: less than one row height below the upper edge.
    let at_top = || offset().is_some_and(|y| (0.0..20.0).contains(&y));
    for _ in 0..1000 {
        context.iteration(false);
        std::thread::sleep(Duration::from_millis(3));
    }
    assert!(at_top(), "target is at {:?}", offset());

    window.destroy();
    std::fs::remove_dir_all(&root).unwrap();
}
