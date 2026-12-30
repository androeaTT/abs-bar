//! Icons of installed applications, found by window class.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gio_unix::DesktopAppInfo;
use gtk::gio::{self, prelude::*};

/// Maps window classes to values. Exact desktop file names win over looser matches.
#[derive(Debug)]
struct Index<T> {
    exact: HashMap<String, T>,
    loose: HashMap<String, T>,
}

impl<T: Clone> Index<T> {
    /// Takes desktop file ids, `StartupWMClass` values and what to find by them.
    fn new(apps: impl IntoIterator<Item = (String, Option<String>, T)>) -> Self {
        let mut this = Self { exact: HashMap::new(), loose: HashMap::new() };
        for (id, class, value) in apps {
            let id = id.strip_suffix(".desktop").unwrap_or(&id);
            if let Some(class) = class {
                this.loose.entry(class.to_lowercase()).or_insert(value.clone());
            }
            this.loose.entry(id.to_lowercase()).or_insert(value.clone());
            this.exact.insert(id.into(), value);
        }
        this
    }

    fn find(&self, class: &str) -> Option<T> {
        self.exact.get(class).or_else(|| self.loose.get(&class.to_lowercase())).cloned()
    }
}

/// Installed applications, re-read when they change.
#[derive(Clone)]
pub struct Apps {
    index: Rc<RefCell<Option<Index<gio::Icon>>>>,
    _monitor: gio::AppInfoMonitor,
}

impl Default for Apps {
    fn default() -> Self {
        let index = Rc::new(RefCell::new(None));
        let monitor = gio::AppInfoMonitor::get();
        let weak = Rc::downgrade(&index);
        monitor.connect_changed(move |_| {
            if let Some(index) = weak.upgrade() {
                *index.borrow_mut() = None;
            }
        });
        Self { index, _monitor: monitor }
    }
}

impl Apps {
    pub fn icon(&self, class: &str) -> Option<gio::Icon> {
        self.index.borrow_mut().get_or_insert_with(read).find(class)
    }
}

fn read() -> Index<gio::Icon> {
    Index::new(gio::AppInfo::all().into_iter().filter_map(|app| {
        let class = app
            .downcast_ref::<DesktopAppInfo>()
            .and_then(|app| app.startup_wm_class())
            .map(Into::into);
        Some((app.id()?.into(), class, app.icon()?))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_by_id_then_by_class() {
        let index = Index::new([
            ("firefox.desktop".to_string(), None, 1),
            ("code.desktop".to_string(), Some("Code".to_string()), 2),
            ("other.desktop".to_string(), Some("firefox".to_string()), 3),
            ("org.telegram.desktop.desktop".to_string(), None, 4),
        ]);
        assert_eq!(index.find("firefox"), Some(1));
        assert_eq!(index.find("Code"), Some(2));
        assert_eq!(index.find("Firefox"), Some(1));
        assert_eq!(index.find("org.telegram.desktop"), Some(4));
        assert_eq!(index.find("unknown"), None);
    }
}
