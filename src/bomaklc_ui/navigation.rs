//! The active path is unique. Revisiting an ancestor unwinds the path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Page {
    #[default]
    Home,
    Review,
    Checks,
    Restore,
    Export,
    Cleanup,
    Manual,
    Settings,
}

#[derive(Default)]
pub(super) struct Navigation {
    pub current: Page,
    parents: Vec<Page>,
}

impl Navigation {
    pub fn parent(&self) -> Page {
        self.parents.last().copied().unwrap_or_default()
    }

    // The save sheet is finished. Back must never lead to another export.
    pub fn after_export(&mut self, backup_ready: bool) -> Page {
        self.go(Page::Review);
        if backup_ready {
            Page::Cleanup
        } else {
            Page::Review
        }
    }

    pub fn go(&mut self, target: Page) {
        if target == self.current {
            return;
        }
        match target {
            Page::Home => self.parents.clear(),
            Page::Review => {
                self.parents.clear();
                self.parents.push(Page::Home);
            }
            _ => {
                if let Some(index) = self.parents.iter().position(|p| *p == target) {
                    self.parents.truncate(index);
                } else {
                    self.parents.push(self.current);
                }
            }
        }
        self.current = target;
    }
}

#[cfg(test)]
mod tests {
    use super::{Navigation, Page::*};

    #[test]
    fn successful_backup_leads_to_connection_and_back_to_review() {
        let mut nav = Navigation::default();
        for ready in [true, false] {
            for page in [Review, Cleanup, Export] {
                nav.go(page);
            }
            let next = nav.after_export(ready);
            nav.go(next);
            if ready {
                assert_eq!(nav.current, Cleanup);
                nav.go(nav.parent());
            }
            assert_eq!(nav.current, Review);
            assert_eq!(nav.parent(), Home);
        }
    }

    #[test]
    fn back_from_cleanup_does_not_reopen_it_from_settings() {
        let mut nav = Navigation::default();
        for origin in [Home, Review] {
            nav.go(origin);
            for _ in 0..20 {
                nav.go(Settings);
                nav.go(Cleanup);
                nav.go(nav.parent());
                assert_eq!(nav.current, Settings);
                nav.go(nav.parent());
                assert_eq!(nav.current, origin);
            }
            nav.go(nav.parent());
            assert_eq!(nav.current, Home);
        }
    }

    #[test]
    fn restore_never_leaves_a_hidden_step_behind_the_current_review() {
        for path in [vec![Home], vec![Review], vec![Review, Export]] {
            let mut nav = Navigation::default();
            for page in &path {
                nav.go(*page);
            }
            let original = nav.current;
            nav.go(Restore);
            nav.go(Restore);
            nav.go(nav.parent());
            assert_eq!(nav.current, original);
            nav.go(Restore);
            nav.go(Review);
            assert_eq!(nav.parent(), Home);
        }
    }

    #[test]
    fn home_and_new_reviews_forget_the_previous_branch() {
        let mut nav = Navigation::default();
        for page in [Review, Settings, Cleanup, Cleanup, Home, Settings] {
            nav.go(page);
        }
        assert_eq!(nav.parent(), Home);
        for page in [Cleanup, Review, Export] {
            nav.go(page);
        }
        nav.go(nav.parent());
        assert_eq!(nav.current, Review);
        nav.go(nav.parent());
        assert_eq!(nav.current, Home);
    }
}
