use std::cell::{Cell, Ref, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use rot_base::stats::{self, Stat};
use rot_text::TextSystem;
use rot_theme::Tokens;

use crate::image::ImageStore;
use crate::theme::{Theme, builtin_tokens};

type AppStyle = Box<dyn Fn(&mut Theme)>;

pub type Wake = Arc<dyn Fn() + Send + Sync>;

thread_local! {
    static CURRENT: RefCell<Weak<Env>> = const { RefCell::new(Weak::new()) };
    static WAKE: RefCell<Option<Wake>> = const { RefCell::new(None) };
}

pub fn set_wake(f: impl Fn() + Send + Sync + 'static) {
    let w: Wake = Arc::new(f);
    WAKE.with(|c| {
        if let Ok(mut slot) = c.try_borrow_mut() {
            *slot = Some(w);
        }
    });
}

pub(crate) fn wake() -> Option<Wake> {
    WAKE.with(|c| c.try_borrow().ok().and_then(|s| s.clone()))
}

pub struct Env {
    pub text: RefCell<TextSystem>,
    theme: RefCell<Theme>,
    epoch: Cell<u64>,
    app_style: RefCell<Option<AppStyle>>,

    pub images: RefCell<ImageStore>,
}

impl Env {
    fn new(tokens: &Tokens) -> Env {
        let mut text = TextSystem::new();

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

    pub fn current() -> Rc<Env> {
        Env::acquire(None)
    }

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

    pub fn theme(&self) -> Ref<'_, Theme> {
        self.theme.borrow()
    }

    pub(crate) fn theme_cell(&self) -> &RefCell<Theme> {
        &self.theme
    }

    pub fn epoch(&self) -> u64 {
        self.epoch.get()
    }

    pub fn bump_epoch(&self) {
        self.epoch.set(self.epoch.get().wrapping_add(1).max(1));
    }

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
