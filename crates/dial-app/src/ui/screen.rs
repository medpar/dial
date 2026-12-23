//! A screen: its state, and how it asks to be drawn again.

use super::el::{El, FieldKey};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

/// Clones what a closure takes with it.
#[macro_export]
macro_rules! with {
    ($($x:ident),+ => $f:expr) => {{ $(let $x = $x.clone();)+ $f }};
}

pub trait Screen {
    fn view(self: Rc<Self>) -> El;

    fn ui(&self) -> &Rc<Ui>;

    /// Arrows, Return and Escape when nothing else wants them.
    fn key(self: Rc<Self>, _key: FieldKey) -> bool {
        false
    }

    /// Sheets that must not be closed right now say no.
    fn can_close(&self) -> bool {
        true
    }
}

/// What every screen needs besides its own state.
#[derive(Default)]
pub struct Ui {
    hot: RefCell<HashSet<String>>,
    draw: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Ui {
    /// Whoever shows the screen says how to redraw it.
    pub fn attach(&self, draw: impl Fn() + 'static) {
        *self.draw.borrow_mut() = Some(Rc::new(draw));
    }

    pub fn redraw(&self) {
        let draw = self.draw.borrow().clone();
        if let Some(draw) = draw {
            draw();
        }
    }

    /// Whether the pointer is over the thing with this key.
    pub fn hot(&self, key: &str) -> bool {
        self.hot.borrow().contains(key)
    }

    /// Lets `el` answer to `hot(key)`.
    pub fn track(self: &Rc<Self>, key: &str, el: El) -> El {
        let me = Rc::downgrade(self);
        let key = key.to_string();
        el.act(|a| {
            a.hover = Some(Rc::new(move |on| {
                let Some(ui) = me.upgrade() else { return };
                let changed = if on {
                    ui.hot.borrow_mut().insert(key.clone())
                } else {
                    ui.hot.borrow_mut().remove(&key)
                };
                if changed {
                    ui.redraw();
                }
            }))
        })
    }
}
