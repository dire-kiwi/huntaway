//! The new task dialog's files (task/Attachments.tsx): those attached so far, each removable, and the Attach button.

use gpui::{
    AnyElement, IntoElement, ParentElement, SharedString, Styled, WeakEntity, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::{Icon, icon, theme, tooltip};

use super::{Facts, NewTask, PickedFile};
use crate::composer::parts::chip;
use crate::images::attachments;

/// The files attached so far (`DraftAttachments`): a picture's thumbnail, which opens it, another file's chip, which
/// downloads it, one still uploading; and why one couldn't be.
pub(super) fn attached(
    d: &NewTask,
    f: &Facts,
    client: Option<&Client>,
    this: &WeakEntity<NewTask>,
) -> Option<AnyElement> {
    if d.files.is_empty() && d.uploading.is_empty() && d.attach_err.is_none() {
        return None;
    }
    let uploaded = d.files.iter().map(|file| {
        let shown = match client {
            Some(c) => attachments::list(c, &f.host_id, std::slice::from_ref(file)),
            None => chip(&file.name, false),
        };
        (file.id.clone(), file.name.clone(), shown)
    });
    let pending = d
        .uploading
        .iter()
        .map(|(key, name)| (key.to_string(), name.clone(), chip(name, true)));
    let items = uploaded.chain(pending).map(|(key, name, shown)| {
        let this = this.clone();
        let group = SharedString::from(format!("attached-{key}"));
        div().group(group.clone()).relative().child(shown).child(
            div()
                .id(SharedString::from(format!("remove-{key}")))
                // Not the file under it: a press would open or download it too.
                .occlude()
                .absolute()
                .top(px(-6.))
                .right(px(-6.))
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.))
                .rounded_full()
                .border_1()
                .border_color(theme::line_strong())
                .bg(theme::panel_2())
                .cursor_pointer()
                // Shown on hover; always on a touch screen (`touch:opacity-100`).
                .when(!huntaway_widgets::touch(), |d| {
                    d.opacity(0.).group_hover(group, |s| s.opacity(1.))
                })
                .tooltip(tooltip::text("Remove"))
                .child(icon(Icon::X, 10., theme::muted()))
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |d, cx| d.remove_file(&key, cx));
                })
                .a11y(
                    Node::new(Role::Button)
                        .name(format!("Remove {name}"))
                        .title("Remove"),
                ),
        )
    });
    let shown = div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(div().flex().flex_wrap().gap(px(8.)).children(items))
        .when_some(d.attach_err.clone(), |d, e| {
            d.child(
                div()
                    .text_tw_xs()
                    .text_color(theme::tw::red_400())
                    .child(huntaway_a11y::text(e)),
            )
        });
    Some(shown.into_any_element())
}

/// The form's `<input type="file">` (hidden in React's, nothing here): files given to it in the page are attached as
/// picked ones are.
pub(super) fn input(this: &WeakEntity<NewTask>) -> impl IntoElement {
    let this = this.clone();
    div()
        .size_0()
        .a11y(Node::new(Role::FileInput).handler(move |request, _, cx| {
            if let huntaway_a11y::Request::File { name, data } = request {
                let file = PickedFile {
                    name: name.clone(),
                    data: data.clone(),
                };
                let _ = this.update(cx, |d, cx| d.attach(vec![file], cx));
            }
        }))
}
