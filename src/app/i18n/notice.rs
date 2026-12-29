//! Messages that outlive the event that produced them. A notice stores what happened and
//! the values needed to describe it, never a pre-rendered English sentence, so switching
//! language also re-renders the status bar, open jobs and errors already on screen.
//!
//! A notice is a small closure that renders the message for the language it is given.
//! Both complete sentences are written in that closure with `trf!`, so the compiler
//! checks that neither language, nor any placeholder, is missing.

use std::sync::Arc;

use super::{tr, Language};

#[derive(Clone)]
pub(crate) struct Notice {
    render: Arc<dyn Fn(Language) -> String + Send + Sync>,
}

impl std::fmt::Debug for Notice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Notice")
    }
}

impl Notice {
    /// Build a notice from a value and its bilingual sentence. The closure may be called
    /// any number of times, once per frame in the status bar, so it must not consume its
    /// captured values.
    pub(crate) fn new(render: impl Fn(Language) -> String + Send + Sync + 'static) -> Self {
        Self {
            render: Arc::new(render),
        }
    }

    /// A fixed sentence with no values.
    pub(crate) fn tr(en: &'static str, zh: &'static str) -> Self {
        Self::new(move |lang| tr(lang, en, zh).to_string())
    }

    /// Text owned by CVS, the server, the operating system or another program. Shown as
    /// it came; never translated or rewritten.
    pub(crate) fn raw(text: impl Into<String>) -> Self {
        let text = text.into();
        Self::new(move |_| text.clone())
    }

    /// The message as it should be drawn in `lang`.
    pub(crate) fn text(&self, lang: Language) -> String {
        (self.render)(lang)
    }
}
