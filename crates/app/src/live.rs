//! What the window and the session of its world tell each other at each frame.

use crate::app::App;
use crate::tool;
use i18n::tr;
use session::{Documents, News, Say};

impl App {
    /// At the start of a frame, so that it already shows what came.
    pub fn hear_news(&mut self) {
        let Some(world) = &self.world else { return };
        for news in world.session.news() {
            let Some(news) = self.live.came(news) else { continue };
            match &news {
                News::NotSaved(failure) => self.follow_saving(failure.clone()),
                News::Refused { because, .. } => {
                    self.tools.unsent.refusal = Some(because.to_string());
                    self.status = Some((tr!("Your last change was not taken: {reason}", reason = because), true));
                }
                _ => {}
            }
            if let Some(world) = &mut self.world {
                world.on_news(&news);
            }
            tool::ALL.iter().for_each(|tool| (tool.on_news)(self, &news));
        }
        self.hear_styles();
    }

    /// At its end, once everything was drawn and typed.
    pub fn say_changes(&mut self) {
        if let Some(world) = &self.world {
            self.live.outgoing().into_iter().for_each(|say| world.session.say(say));
            if std::mem::take(&mut self.tools.unsent.must_hurry) {
                world.session.say(Say::Hurry);
            }
        }
    }

    /// Before the world closes: nothing that was typed is left behind.
    pub fn close_documents(&mut self) {
        self.keep_lore_property();
        self.send_styles();
        self.say_changes();
        self.live = Documents::default();
    }
}
