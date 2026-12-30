//! A minimal observable value for the GTK main thread.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

type Listener<T> = Rc<dyn Fn(&T)>;

struct Inner<T> {
    value: RefCell<T>,
    next_id: Cell<u64>,
    listeners: RefCell<BTreeMap<u64, Listener<T>>>,
}

/// Shared value that tells its listeners when it really changes.
pub struct State<T>(Rc<Inner<T>>);

impl<T> Clone for State<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Default + Clone + PartialEq + 'static> Default for State<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: Clone + PartialEq + 'static> State<T> {
    pub fn new(value: T) -> Self {
        Self(Rc::new(Inner {
            value: RefCell::new(value),
            next_id: Cell::new(0),
            listeners: RefCell::default(),
        }))
    }

    pub fn get(&self) -> T {
        self.0.value.borrow().clone()
    }

    /// Stores `value` and notifies listeners, unless it equals the current one.
    pub fn set(&self, value: T) {
        if *self.0.value.borrow() == value {
            return;
        }
        *self.0.value.borrow_mut() = value.clone();
        // Copied out, so that a listener may subscribe, unsubscribe or set again.
        let listeners: Vec<_> = self.0.listeners.borrow().values().cloned().collect();
        for listener in listeners {
            listener(&value);
        }
    }

    /// Calls `f` on every change until the returned guard is dropped.
    #[must_use = "the listener is removed when the subscription is dropped"]
    pub fn subscribe(&self, f: impl Fn(&T) + 'static) -> Subscription {
        let id = self.0.next_id.get();
        self.0.next_id.set(id + 1);
        self.0.listeners.borrow_mut().insert(id, Rc::new(f));
        let inner: Weak<Inner<T>> = Rc::downgrade(&self.0);
        Subscription(Some(Box::new(move || {
            if let Some(inner) = inner.upgrade() {
                let removed = inner.listeners.borrow_mut().remove(&id);
                drop(removed);
            }
        })))
    }

    /// Like [`State::subscribe`], but also calls `f` right away with the current value.
    #[must_use = "the listener is removed when the subscription is dropped"]
    pub fn watch(&self, f: impl Fn(&T) + 'static) -> Subscription {
        f(&self.get());
        self.subscribe(f)
    }
}

/// Removes its listener when dropped.
pub struct Subscription(Option<Box<dyn FnOnce()>>);

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(unsubscribe) = self.0.take() {
            unsubscribe();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifies_only_on_real_changes_and_stops_after_drop() {
        let state = State::new(1);
        let seen = Rc::new(RefCell::new(vec![]));
        let sub = state.watch({
            let seen = seen.clone();
            move |v| seen.borrow_mut().push(*v)
        });
        state.set(1);
        state.set(2);
        drop(sub);
        state.set(3);
        assert_eq!(*seen.borrow(), [1, 2]);
    }

    #[test]
    fn listener_may_set_the_state_again() {
        let state = State::new(0);
        let _sub = state.subscribe({
            let state = state.clone();
            move |v| {
                if *v < 3 {
                    state.set(v + 1)
                }
            }
        });
        state.set(1);
        assert_eq!(state.get(), 3);
    }
}
