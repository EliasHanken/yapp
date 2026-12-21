//! Reporting from the chat (beta slice 5a): Report… on a message's More, on a person's
//! menu in the members panel, or on a friend request's ⋯ on the Requests page opens the
//! report sheet (`report_sheet.rs`); once it's sent, a toast says so.

use gpui::{AppContext as _, Context, Window};
use yapp_client_core::cache::MessageView;

use crate::blocking::shown_name;
use crate::report_sheet::{ReportSheet, ReportSheetEvent, ReportSubject};
use crate::shell::{ModalKind, Shell};

impl Shell {
    /// Report… on `row`, in the open channel.
    pub(crate) fn report_row(
        &mut self,
        row: &MessageView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(channel), Some(message)) = (self.channel, row.id) else {
            return;
        };
        let subject = ReportSubject::Message {
            channel,
            message,
            author: shown_name(&row.author).to_owned(),
        };
        self.open_report(subject, window, cx);
    }

    /// Open the report sheet for `subject`.
    pub(crate) fn open_report(
        &mut self,
        subject: ReportSubject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let sent = subject.sent();
        let sheet = cx.new(|cx| ReportSheet::new(rt, client, theme, subject, window, cx));
        let sub = cx.subscribe_in(
            &sheet,
            window,
            move |this, _, event: &ReportSheetEvent, window, cx| {
                this.close_modal(window, cx);
                if let ReportSheetEvent::Sent = event {
                    this.show_toast(sent, None, cx);
                }
            },
        );
        self.open_modal(ModalKind::Report, sheet, sub, window, cx);
    }
}
