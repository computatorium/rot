//! The per-thread environment every [`crate::Ui`] of a thread shares.
//!
//! One [`Env`] owns the things that must exist once per application, not
//! once per surface: the font collection and glyph cache
//! ([`rot_text::TextSystem`]), the resolved [`Theme`] and the
//! [`ImageStore`]. The main window, its popups, its dialogs and every bar
//! of the shell hold clones of the same `Rc<Env>`, so a popup costs a tree,
//! not a font database.
//!
//! # Invariants
//!
//! - **One per thread.** [`Env::current`] returns the live environment of
//!   the thread or makes one; the registry holds it weakly, so it lives as
//!   long as some `Ui` does and a later `Ui` starts afresh.
//! - **Epoch.** Everything derived from the theme (layout, cached text,
//!   cached icons) is valid for one *epoch*. Any change to the tokens or
//!   the app style bumps it; a `Ui` compares the epoch it last laid out
//!   under with the current one at the start of every layout and, if they
//!   differ, invalidates all of its nodes and damages its whole surface.
//!   So one `set_tokens` restyles every surface of the thread, whichever
//!   `Ui` it was called on.
//! - **Borrows.** The `RefCell`s are borrowed only by top-level `Ui`
//!   methods and never across an `App` callback. A borrow that fails
//!   (an app holding [`Ui::theme`](crate::Ui::theme) across a restyle, a
//!   model callback re-entering the text system) skips that work and
//!   counts [`Stat::EnvReentry`] instead of panicking; tests assert the
//!   counter stays zero.
//! - **The theme cell is only ever mutably borrowed to swap in a finished
//!   value** (no foreign code runs under the borrow), so
//!   [`Env::theme`] can always borrow.

use std::cell::{Cell, Ref, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use rot_base::stats::{self, Stat};
use rot_text::TextSystem;
use rot_theme::Tokens;

use crate::image::ImageStore;
use crate::theme::{Theme, builtin_tokens};

/// App-wide restyling hook ([`crate::Ui::set_app_style`]).
type AppStyle = Box<dyn Fn(&mut Theme)>;

/// A callback the image loader thread uses to wake the event loop.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

thread_local! {
    static CURRENT: RefCell<Weak<Env>> = const { RefCell::new(Weak::new()) };
    static WAKE: RefCell<Option<Wake>> = const { RefCell::new(None) };
}

/// Install the hook the image loader calls (from its own thread) after it
/// finishes a job, so the event loop of **this** thread wakes up and
/// repaints the widgets that were waiting. The platform layer sets it once
/// per loop; it only affects image stores created afterwards.
pub fn set_wake(f: impl Fn() + Send + Sync + 'static) {
    let w: Wake = Arc::new(f);
    WAKE.with(|c| {
        if let Ok(mut slot) = c.try_borrow_mut() {
            *slot = Some(w);
        }
    });
}

/// The installed wake hook of this thread.
pub(crate) fn wake() -> Option<Wake> {
    WAKE.with(|c| c.try_borrow().ok().and_then(|s| s.clone()))
}

/// What every `Ui` of a thread shares (see the module docs).
pub struct Env {
    /// The one font collection, shaper and glyph cache of the thread.
    pub text: RefCell<TextSystem>,
    theme: RefCell<Theme>,
    epoch: Cell<u64>,
    app_style: RefCell<Option<AppStyle>>,
    /// Decoded icons and scaled images; see [`ImageStore`].
    pub images: RefCell<ImageStore>,
}

impl Env {
    fn new(tokens: &Tokens) -> Env {
        // TextSystem::new counts Stat::TextSystems itself.
        let mut text = TextSystem::new();
        // Script fallback follows the user's language (Han unification).
        if let Some(tag) = rot_core::locale::language_tag() {
            text.set_locale(&tag);
        }
        Env {
            text: RefCell::new(text),
            theme: RefCell::new(Theme::from_tokens(tokens)),
            epoch: Cell::new(1),
            app_style: RefCell::new(None),
            images: RefCell::new(ImageStore::new()),
        }
    }

    /// The live environment of this thread, or a new one with the built-in
    /// theme.
    pub fn current() -> Rc<Env> {
        Env::acquire(None)
    }

    /// The environment for a `Ui` built from `tokens`: the thread's live
    /// one, restyled when its tokens differ, or a new one.
    pub(crate) fn for_tokens(tokens: &Tokens) -> Rc<Env> {
        Env::acquire(Some(tokens))
    }

    fn acquire(tokens: Option<&Tokens>) -> Rc<Env> {
        let live = CURRENT.with(|c| c.try_borrow().ok().and_then(|w| w.upgrade()));
        if let Some(env) = live {
            if let Some(t) = tokens {
                env.set_tokens_if_changed(t);
            }
            return env;
        }
        let env = Rc::new(match tokens {
            Some(t) => Env::new(t),
            None => Env::new(&builtin_tokens()),
        });
        CURRENT.with(|c| {
            if let Ok(mut w) = c.try_borrow_mut() {
                *w = Rc::downgrade(&env);
            }
        });
        env
    }

    /// The resolved theme. Do not hold the borrow across a restyle
    /// ([`Env::set_tokens`] then skips and counts [`Stat::EnvReentry`]).
    pub fn theme(&self) -> Ref<'_, Theme> {
        self.theme.borrow()
    }

    /// The theme cell, for passes that hold the borrow across widget calls
    /// ([`crate::Ui`] only).
    pub(crate) fn theme_cell(&self) -> &RefCell<Theme> {
        &self.theme
    }

    /// The current epoch (see the module docs); never 0.
    pub fn epoch(&self) -> u64 {
        self.epoch.get()
    }

    /// Everything derived from the theme is stale from now on.
    pub fn bump_epoch(&self) {
        self.epoch.set(self.epoch.get().wrapping_add(1).max(1));
    }

    /// Live theme change: rebuild the theme from `t`, re-apply the app
    /// style and bump the epoch. False (and nothing changes) if a borrow of
    /// the theme is held elsewhere.
    pub fn set_tokens(&self, t: &Tokens) -> bool {
        let mut theme = Theme::from_tokens(t);
        if let Ok(style) = self.app_style.try_borrow()
            && let Some(f) = style.as_ref()
        {
            f(&mut theme);
            theme.refresh_text_styles();
        }
        self.swap_theme(theme)
    }

    fn set_tokens_if_changed(&self, t: &Tokens) {
        if self.theme().tokens != *t {
            self.set_tokens(t);
        }
    }

    /// App-wide restyling: apply `f` to the current theme now and again
    /// after every token change.
    pub fn set_app_style(&self, f: impl Fn(&mut Theme) + 'static) {
        let mut theme = self.theme().clone();
        f(&mut theme);
        theme.refresh_text_styles();
        if let Ok(mut slot) = self.app_style.try_borrow_mut() {
            *slot = Some(Box::new(f));
        }
        self.swap_theme(theme);
    }

    fn swap_theme(&self, theme: Theme) -> bool {
        match self.theme.try_borrow_mut() {
            Ok(mut cur) => *cur = theme,
            Err(_) => {
                stats::count(Stat::EnvReentry);
                return false;
            }
        }
        self.bump_epoch();
        true
    }

    /// Bring the shared caches up to date: reload icons when the process
    /// resolver changed, then store what the loader has finished. Cheap
    /// when nothing happened.
    pub(crate) fn sync(&self) {
        let Ok(mut images) = self.images.try_borrow_mut() else {
            stats::count(Stat::EnvReentry);
            return;
        };
        if images.resolver_changed() {
            images.clear();
            drop(images);
            self.bump_epoch();
        } else {
            images.poll();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_environment_per_thread_and_it_dies_with_its_last_user() {
        let a = Env::current();
        let b = Env::current();
        assert!(Rc::ptr_eq(&a, &b));
        drop((a, b));
        let c = Env::current();
        assert_eq!(c.epoch(), 1, "a fresh environment");
    }

    #[test]
    fn restyling_bumps_the_epoch_and_an_equal_theme_does_not() {
        let env = Env::current();
        let e = env.epoch();
        let tokens = env.theme().tokens.clone();
        env.set_tokens_if_changed(&tokens);
        assert_eq!(env.epoch(), e, "same tokens: no change");
        let mut other = tokens.clone();
        other.colors.text = rot_theme::Rgba::rgb(1, 2, 3);
        assert!(env.set_tokens(&other));
        assert_eq!(env.epoch(), e + 1);
        assert_eq!(env.theme().tokens.colors.text, other.colors.text);
    }

    #[test]
    fn the_app_style_survives_a_token_change() {
        let env = Env::current();
        env.set_app_style(|t| t.label.pad_x = 7.0);
        assert_eq!(env.theme().label.pad_x, 7.0);
        let mut other = env.theme().tokens.clone();
        other.colors.text = rot_theme::Rgba::rgb(9, 9, 9);
        env.set_tokens(&other);
        assert_eq!(env.theme().label.pad_x, 7.0);
    }

    #[test]
    fn a_held_theme_borrow_skips_the_restyle_and_counts_it() {
        let env = Env::current();
        let before = stats::get(Stat::EnvReentry);
        let held = env.theme();
        let mut other = held.tokens.clone();
        other.colors.text = rot_theme::Rgba::rgb(5, 5, 5);
        assert!(!env.set_tokens(&other));
        drop(held);
        assert_eq!(stats::get(Stat::EnvReentry), before + 1);
    }
}
