//! packages/shared/src/images.ts (HE-148, HE-153): the `images` MCP server, which generates and edits images with the
//! Antigravity account. The thread shows a generated or edited image in place of its call: the attachment the call's
//! answer names.

use std::sync::LazyLock;

use fancy_regex::Regex;

/// The server's name, as runs are given it and as a project turns it off by.
pub const IMAGES_SERVER: &str = "images";
pub const GENERATE_IMAGE_TOOL: &str = "generate_image";
pub const EDIT_IMAGE_TOOL: &str = "edit_image";

static KEPT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"attachments[/\\]([0-9A-Fa-f]{32})[/\\]([A-Za-z0-9._-]+\.(?:png|jpg|webp|gif))")
        .expect("the pattern compiles")
});

/// An attachment a call's answer names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptImage {
    pub id: String,
    pub name: String,
}

/// The attachment a `generate_image` or `edit_image` call's answer says it kept the image as.
pub fn generated_image(answer: &str) -> Option<KeptImage> {
    let m = KEPT.captures(answer).ok()??;
    Some(KeptImage {
        id: m.get(1)?.as_str().to_owned(),
        name: m.get(2)?.as_str().to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    fn kept(name: &str) -> Option<KeptImage> {
        Some(KeptImage {
            id: ID.into(),
            name: name.into(),
        })
    }

    #[test]
    fn finds_the_attachment_the_answer_says_it_was_kept_as_past_the_agents_own_copy() {
        let answer = format!(
            "[image]\nImage {ID} is in the gallery.\nA copy you can use: /tmp/t/images/01234567-barn.jpg\n(Kept as /data/attachments/{ID}/barn.jpg.)"
        );
        assert_eq!(generated_image(&answer), kept("barn.jpg"));
        let windows = format!("C:\\data\\attachments\\{ID}\\barn.png");
        assert_eq!(generated_image(&windows), kept("barn.png"));
    }

    #[test]
    fn is_none_for_a_failure_or_a_file_that_isnt_an_image() {
        assert_eq!(generated_image("Antigravity made no image."), None);
        assert_eq!(
            generated_image(&format!("/data/attachments/{ID}/page.html")),
            None
        );
    }
}
