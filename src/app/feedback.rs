//! Feedback for actions that have no local place of their own.
//!
//! Ambient state (file counts, server listing progress) stays in the status bar.
//! An `OperationNotice` is the one message from a user action that the message bar
//! shows above it, with a tone that decides how long it stays on screen.

use std::time::{Duration, Instant};

use crate::app::i18n::{Language, Notice};
use crate::app::App;

/// How long a notice stays on screen. `None` means it waits for the user or the next
/// notice instead of timing out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoticeTone {
    Info,
    Success,
    Warning,
    Error,
    Busy,
}

impl NoticeTone {
    pub(crate) fn lifetime(self) -> Option<Duration> {
        match self {
            Self::Success => Some(Duration::from_secs(4)),
            Self::Info => Some(Duration::from_secs(5)),
            Self::Warning => Some(Duration::from_secs(8)),
            Self::Error | Self::Busy => None,
        }
    }
}

/// A follow-up the message bar offers for the current notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoticeAction {
    OpenConsole,
}

/// One action result held for the message bar.
pub(crate) struct OperationNotice {
    pub(crate) notice: Notice,
    pub(crate) tone: NoticeTone,
    pub(crate) action: Option<NoticeAction>,
    pub(crate) expires_at: Option<Instant>,
}

impl OperationNotice {
    pub(crate) fn new(
        notice: Notice,
        tone: NoticeTone,
        action: Option<NoticeAction>,
        now: Instant,
    ) -> Self {
        Self {
            notice,
            tone,
            action,
            expires_at: tone.lifetime().map(|lifetime| now + lifetime),
        }
    }

    pub(crate) fn expired(&self, now: Instant) -> bool {
        self.expires_at.is_some_and(|deadline| now >= deadline)
    }

    pub(crate) fn text(&self, lang: Language) -> String {
        self.notice.text(lang)
    }
}

impl App {
    pub(crate) fn notify(&mut self, tone: NoticeTone, notice: Notice) {
        self.show_notice(notice, tone, None, Instant::now());
    }

    pub(crate) fn notify_with_action(
        &mut self,
        tone: NoticeTone,
        notice: Notice,
        action: NoticeAction,
    ) {
        self.show_notice(notice, tone, Some(action), Instant::now());
    }

    pub(crate) fn notify_success(&mut self, notice: Notice) {
        self.notify(NoticeTone::Success, notice);
    }

    pub(crate) fn notify_info(&mut self, notice: Notice) {
        self.notify(NoticeTone::Info, notice);
    }

    pub(crate) fn notify_warning(&mut self, notice: Notice) {
        self.notify(NoticeTone::Warning, notice);
    }

    pub(crate) fn notify_error(&mut self, notice: Notice) {
        self.notify(NoticeTone::Error, notice);
    }

    pub(crate) fn notify_error_console(&mut self, notice: Notice) {
        self.notify_with_action(NoticeTone::Error, notice, NoticeAction::OpenConsole);
    }

    pub(crate) fn notify_busy(&mut self, notice: Notice) {
        self.notify(NoticeTone::Busy, notice);
    }

    fn show_notice(
        &mut self,
        notice: Notice,
        tone: NoticeTone,
        action: Option<NoticeAction>,
        now: Instant,
    ) {
        self.notice = Some(OperationNotice::new(notice, tone, action, now));
    }

    #[cfg(test)]
    pub(crate) fn notify_at(
        &mut self,
        tone: NoticeTone,
        notice: Notice,
        action: Option<NoticeAction>,
        now: Instant,
    ) {
        self.show_notice(notice, tone, action, now);
    }

    pub(crate) fn expire_notice(&mut self, now: Instant) {
        if self
            .notice
            .as_ref()
            .is_some_and(|notice| notice.expired(now))
        {
            self.notice = None;
        }
    }

    pub(crate) fn notice_deadline(&self) -> Option<Instant> {
        self.notice.as_ref().and_then(|notice| notice.expires_at)
    }

    pub(crate) fn dismiss_notice(&mut self) {
        self.notice = None;
    }

    pub(crate) fn clear_busy_notice(&mut self) {
        if self
            .notice
            .as_ref()
            .is_some_and(|notice| notice.tone == NoticeTone::Busy)
        {
            self.notice = None;
        }
    }

    #[cfg(test)]
    pub(crate) fn notice_text(&self) -> String {
        self.notice
            .as_ref()
            .map(|notice| notice.text(self.lang))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::i18n::{Language, Notice};

    fn notice(text: &'static str) -> Notice {
        Notice::tr(text, text)
    }

    #[test]
    fn success_notices_leave_after_their_lifetime() {
        let now = Instant::now();
        let notice =
            OperationNotice::new(notice("Preferences saved"), NoticeTone::Success, None, now);

        assert!(!notice.expired(now + Duration::from_secs(3)));
        assert!(notice.expired(now + Duration::from_secs(4)));
    }

    #[test]
    fn warning_notices_stay_longer_than_info_notices() {
        let now = Instant::now();
        let info = OperationNotice::new(notice("Stopped"), NoticeTone::Info, None, now);
        let warning = OperationNotice::new(notice("Select a file"), NoticeTone::Warning, None, now);

        assert!(info.expired(now + Duration::from_secs(5)));
        assert!(!warning.expired(now + Duration::from_secs(5)));
        assert!(warning.expired(now + Duration::from_secs(8)));
    }

    #[test]
    fn errors_and_busy_notices_wait_for_the_user_or_the_next_notice() {
        let now = Instant::now();
        let later = now + Duration::from_secs(24 * 60 * 60);
        let error = OperationNotice::new(
            notice("Could not open the file"),
            NoticeTone::Error,
            Some(NoticeAction::OpenConsole),
            now,
        );
        let busy = OperationNotice::new(notice("Reading history…"), NoticeTone::Busy, None, now);

        assert!(!error.expired(later));
        assert!(!busy.expired(later));
        assert_eq!(error.action, Some(NoticeAction::OpenConsole));
    }

    #[test]
    fn the_text_follows_a_language_switch() {
        let now = Instant::now();
        let notice = OperationNotice::new(
            Notice::tr("Preferences saved", "偏好设置已保存"),
            NoticeTone::Success,
            None,
            now,
        );

        assert_eq!(notice.text(Language::En), "Preferences saved");
        assert_eq!(notice.text(Language::ZhHans), "偏好设置已保存");
    }

    #[test]
    fn a_new_notice_replaces_the_old_one_and_keeps_its_tone() {
        let mut app = crate::app::tests::app_with_rows(Vec::new());

        app.notify_success(Notice::tr("Preferences saved", "偏好设置已保存"));
        assert_eq!(
            app.notice.as_ref().map(|notice| notice.tone),
            Some(NoticeTone::Success)
        );
        assert_eq!(app.notice_text(), "Preferences saved");

        app.notify_error_console(Notice::tr("Could not fetch the file", "无法获取该文件"));
        let notice = app.notice.as_ref().expect("the error is shown");
        assert_eq!(notice.tone, NoticeTone::Error);
        assert_eq!(notice.action, Some(NoticeAction::OpenConsole));
        assert_eq!(app.notice_text(), "Could not fetch the file");
    }

    #[test]
    fn an_expired_notice_disappears_but_an_error_stays() {
        let mut app = crate::app::tests::app_with_rows(Vec::new());
        let now = Instant::now();

        app.notify_at(
            NoticeTone::Success,
            Notice::tr("Saved", "已保存"),
            None,
            now,
        );
        app.expire_notice(now + Duration::from_secs(3));
        assert!(app.notice.is_some(), "a success notice stays for 4 seconds");
        app.expire_notice(now + Duration::from_secs(4));
        assert!(app.notice.is_none(), "the success notice times out");

        app.notify_at(NoticeTone::Error, Notice::tr("Failed", "失败"), None, now);
        app.expire_notice(now + Duration::from_secs(24 * 60 * 60));
        assert!(app.notice.is_some(), "an error waits for the user");
    }

    #[test]
    fn dismissing_clears_the_current_notice() {
        let mut app = crate::app::tests::app_with_rows(Vec::new());
        app.notify_warning(Notice::tr("Select a file", "请选择文件"));
        assert!(app.notice.is_some());

        app.dismiss_notice();

        assert!(app.notice.is_none());
        assert_eq!(app.notice_text(), "");
    }

    #[test]
    fn a_finished_command_clears_a_busy_notice() {
        use cvsdesk::cvs::Msg;
        use std::sync::mpsc::channel;

        let mut app = crate::app::tests::app_with_rows(Vec::new());
        app.notify_busy(Notice::tr("Reading history…", "正在读取历史…"));
        let (tx, rx) = channel();
        app.rx = Some(rx);
        tx.send(Msg::Done(0)).unwrap();

        app.poll();

        assert!(
            app.notice.is_none(),
            "a finished command must not leave its spinner behind"
        );
    }

    #[test]
    fn stopping_without_a_command_is_an_info_notice() {
        let mut app = crate::app::tests::app_with_rows(Vec::new());

        app.stop();

        assert_eq!(app.notice_text(), "No command was running");
        assert_eq!(
            app.notice.as_ref().map(|notice| notice.tone),
            Some(NoticeTone::Info)
        );
    }

    #[test]
    fn a_background_folder_load_does_not_replace_an_action_notice() {
        use crate::app::tests::{loaded, row};

        let mut app = crate::app::tests::app_with_rows(Vec::new());
        app.notify_error(Notice::tr("Could not open the file", "无法打开该文件"));

        app.apply_loaded(loaded(vec![row("a.txt", false)]));

        assert_eq!(app.notice_text(), "Could not open the file");
        assert_eq!(
            app.notice.as_ref().map(|notice| notice.tone),
            Some(NoticeTone::Error)
        );
    }

    #[test]
    fn opening_history_without_a_selection_is_a_warning() {
        let mut app = crate::app::tests::app_with_rows(Vec::new());

        app.history_selected();

        assert_eq!(
            app.notice.as_ref().map(|notice| notice.tone),
            Some(NoticeTone::Warning)
        );
        assert!(app.notice_text().contains("Select one file"));
    }
}
