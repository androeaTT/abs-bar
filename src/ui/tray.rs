//! Button that opens the tray, and the items in it.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use gtk::{gdk, gio, glib, prelude::*};

use super::parts::image_button;
use crate::config::{Config, VAnchor};
use crate::services::tray::{ACTION_PREFIX, Icon, Item, Pixmap, Tray};
use crate::state::Subscription;

/// An item together with its place in the popover.
struct Shown {
    item: Item,
    place: gtk::Box,
    _subscription: Subscription,
}

pub fn new(config: &Config, tray: &Tray) -> (gtk::MenuButton, Subscription) {
    let items = gtk::Box::builder().build();
    let button = gtk::MenuButton::builder()
        .css_classes(["flat"])
        .direction(match config.vanchor {
            VAnchor::Top => gtk::ArrowType::Down,
            VAnchor::Bottom => gtk::ArrowType::Up,
        })
        .popover(&gtk::Popover::builder().child(&items).build())
        .build();

    let shown = RefCell::new(Vec::<Shown>::new());
    let subscription = tray.items.watch(move |current| {
        let mut shown = shown.borrow_mut();
        shown.retain(|old| {
            let stays = current.contains(&old.item);
            if !stays {
                items.remove(&old.place);
            }
            stays
        });
        for (index, item) in current.iter().enumerate() {
            if !shown.iter().any(|old| old.item == *item) {
                let new = show(item);
                let before = index.checked_sub(1).map(|i| &shown[i].place);
                items.insert_child_after(&new.place, before);
                shown.insert(index, new);
            }
        }
    });
    (button, subscription)
}

fn show(item: &Item) -> Shown {
    let place = gtk::Box::builder().build();
    // The button in place: its menu path, which decides what kind of button it is, and its image.
    let current = RefCell::new(None::<(Option<String>, gtk::Image)>);
    let subscription = item.state().watch({
        let (item, place) = (item.clone(), place.clone());
        move |state| {
            let mut current = current.borrow_mut();
            let kept = current.take().filter(|(menu, _)| *menu == state.menu);
            let (_, image) = current.insert(kept.unwrap_or_else(|| {
                if let Some(old) = place.first_child() {
                    place.remove(&old);
                }
                let image = gtk::Image::new();
                let button: gtk::Widget = match &state.menu {
                    Some(path) => menu_button(&item, path, &image).upcast(),
                    None => plain_button(&item, &image).upcast(),
                };
                place.append(&button);
                (state.menu.clone(), image)
            }));
            match gicon(&state.icon) {
                Some(icon) => image.set_from_gicon(&icon),
                None => image.set_icon_name(Some("application-x-executable-symbolic")),
            }
            place.set_tooltip_text(state.title.as_deref());
        }
    });
    Shown { item: item.clone(), place, _subscription: subscription }
}

fn menu_button(item: &Item, path: &str, image: &gtk::Image) -> gtk::MenuButton {
    let menu = item.menu(path);
    let popover = gtk::PopoverMenu::from_model(Some(menu.model()));
    let button = gtk::MenuButton::builder()
        .css_classes(["flat", "circular"])
        .child(image)
        .popover(&popover)
        .build();
    button.insert_action_group(ACTION_PREFIX, Some(menu.actions()));
    popover.connect_show({
        let menu = menu.clone();
        move |_| menu.opened()
    });
    popover.connect_closed(move |_| menu.closed());
    button
}

fn plain_button(item: &Item, image: &gtk::Image) -> gtk::Button {
    let button = image_button(image, &["flat", "circular"]);
    let item = item.clone();
    button.connect_clicked(move |_| item.activate());
    button
}

fn gicon(icon: &Icon) -> Option<gio::Icon> {
    let file = |path: PathBuf| gio::FileIcon::new(&gio::File::for_path(path)).upcast();
    if let Some(name) = &icon.name {
        if Path::new(name).is_absolute() {
            if Path::new(name).exists() {
                return Some(file(name.into()));
            }
        } else if let Some(found) = icon.theme_path.as_deref().and_then(|dir| find(dir, name, 0)) {
            return Some(file(found));
        } else {
            let display = gdk::Display::default()?;
            // Steam and others name an icon the theme lacks and send the picture along.
            if icon.pixmap.is_none() || gtk::IconTheme::for_display(&display).has_icon(name) {
                return Some(gio::ThemedIcon::new(name).upcast());
            }
        }
    }
    icon.pixmap.as_ref().map(|pixmap| texture(pixmap).upcast())
}

fn texture(pixmap: &Pixmap) -> gdk::MemoryTexture {
    gdk::MemoryTexture::new(
        pixmap.width,
        pixmap.height,
        gdk::MemoryFormat::A8r8g8b8,
        &glib::Bytes::from(&pixmap.argb[..]),
        pixmap.width as usize * 4,
    )
}

/// Looks for an icon in the folder of an application, which may or may not be laid out as a theme.
fn find(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let direct = ["svg", "png"].map(|extension| dir.join(format!("{name}.{extension}")));
    if let Some(path) = direct.into_iter().find(|path| path.is_file()) {
        return Some(path);
    }
    // hicolor/48x48/apps
    if depth == 3 {
        return None;
    }
    let mut folders: Vec<_> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect();
    folders.sort();
    folders.iter().find_map(|folder| find(folder, name, depth + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_icons_in_plain_and_themed_folders() {
        let dir = std::env::temp_dir().join(format!("abs-bar-icons-{}", std::process::id()));
        let themed = dir.join("hicolor/48x48/apps");
        std::fs::create_dir_all(&themed).unwrap();
        std::fs::write(dir.join("plain.png"), "").unwrap();
        std::fs::write(themed.join("themed.png"), "").unwrap();
        assert_eq!(find(&dir, "plain", 0), Some(dir.join("plain.png")));
        assert_eq!(find(&dir, "themed", 0), Some(themed.join("themed.png")));
        assert_eq!(find(&dir, "absent", 0), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
