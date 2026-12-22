//! The active window, and what has the keyboard in it.
use super::shell::Shell;
use atspi_connection::common::ObjectRef;
use zbus::Connection;

#[derive(Clone)]
pub(super) enum Desktop {
    Other,
    Searching,
    Gnome(Shell),
}

impl Desktop {
    pub(super) fn shell(&self) -> Option<&Shell> {
        match self {
            Self::Gnome(shell) => Some(shell),
            Self::Other | Self::Searching => None,
        }
    }
}

pub(in crate::linux) struct Active {
    pub(super) connection: Option<Connection>,
    pub(super) desktop: Desktop,
    pub(super) window: Option<ObjectRef>,
    // The window that was active before. GTK 3 deactivates a window while one
    // of its menus is open.
    pub(super) previous: Option<ObjectRef>,
    // What has the keyboard, at most one object for each application. The
    // events of two applications can arrive in any order.
    pub(super) focused: Vec<ObjectRef>,
    // The active window was searched, and it does not tell what has the
    // keyboard. WebKit shows a page from another process.
    pub(super) silent: bool,
    // The window that was active before the backend listened is still sought.
    pub(super) searching_window: bool,
    // Or for what has the keyboard in the active window.
    pub(super) searching_focus: bool,
}

impl Active {
    pub(in crate::linux) fn new() -> Self {
        Self {
            connection: None,
            desktop: Desktop::Other,
            window: None,
            previous: None,
            focused: Vec::new(),
            silent: false,
            searching_window: false,
            searching_focus: false,
        }
    }

    pub(super) fn activate(&mut self, window: ObjectRef) {
        self.searching_window = false;
        self.silent = false;
        // GTK 4 reports the focused object before its window.
        self.focused.retain(|node| node.name == window.name);
        self.previous = None;
        self.window = Some(window);
    }

    pub(super) fn deactivate(&mut self, window: &ObjectRef) {
        if self.window.as_ref() == Some(window) {
            self.previous = self.window.take();
        }
    }

    pub(super) fn focus(&mut self, node: ObjectRef, gained: bool) {
        if self.owns(&node) {
            self.silent = false;
        }
        self.focused
            .retain(|other| *other != node && !(gained && other.name == node.name));
        if gained {
            self.focused.push(node);
        }
    }

    // The active window was searched, completely or not.
    pub(super) fn searched(&mut self, found: Option<ObjectRef>, complete: bool) {
        let known = found.as_ref().is_some_and(|node| self.owns(node));
        if let Some(node) = found {
            self.focus(node, true);
        }
        self.silent = complete && !known;
    }

    #[cfg(feature = "fixture")]
    pub(in crate::linux) fn lose_focus(&mut self) {
        self.focused = self.window.iter().cloned().collect();
    }

    fn owns(&self, node: &ObjectRef) -> bool {
        let window = self.window.as_ref();
        window.is_some_and(|window| window.name == node.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(application: &str, path: &str) -> ObjectRef {
        ObjectRef {
            name: application.try_into().unwrap(),
            path: path.try_into().unwrap(),
        }
    }

    #[test]
    fn the_focus_of_an_application_survives_its_own_window_events() {
        let window = object(":1.5", "/window");
        let [button, field] = ["/button", "/field"].map(|path| object(":1.5", path));
        let mut active = Active::new();
        active.searching_window = true;
        // GTK 4 reports the focused object before its window, GTK 3 after it.
        active.focus(button.clone(), true);
        active.activate(window.clone());
        assert_eq!(active.focused, std::slice::from_ref(&button));
        assert!(!active.searching_window);

        active.focus(field.clone(), true);
        active.focus(button, false);
        assert_eq!(active.focused, std::slice::from_ref(&field));

        // GTK 3 deactivates the window of an open menu.
        active.deactivate(&window);
        assert_eq!((active.window, active.previous), (None, Some(window)));
        assert_eq!(active.focused, [field]);
    }

    #[test]
    fn a_silent_window_can_tell_its_focus_again() {
        let mut active = Active::new();
        active.activate(object(":1.5", "/window"));
        active.searched(None, false);
        assert!(!active.silent, "the search was not complete");
        active.searched(None, true);
        assert!(active.silent);

        // WebKit shows a page from another process.
        active.focus(object(":1.9", "/link"), true);
        assert!(active.silent);
        active.focus(object(":1.5", "/button"), true);
        assert!(!active.silent);

        active.searched(None, true);
        active.activate(object(":1.6", "/window"));
        assert!(!active.silent);
    }

    #[test]
    fn the_next_window_does_not_keep_the_focus_of_another_application() {
        let mut active = Active::new();
        active.activate(object(":1.5", "/window"));
        active.focus(object(":1.5", "/button"), true);
        active.activate(object(":1.6", "/window"));
        assert!(active.focused.is_empty());
    }
}
