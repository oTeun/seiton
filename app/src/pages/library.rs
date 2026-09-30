//! Library page: configured folders (scanning and playback arrive with M4).

use gpui::{Context, Div, ParentElement as _, Styled as _, div, px};
use seiton_ui::icons::Icon;
use seiton_ui::theme::{Theme, layout};

use super::{empty_state, section_title};
use crate::shell::Shell;

impl Shell {
    pub(crate) fn library_body(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let folders = self.state.read(cx).settings.library.folders.clone();
        if folders.is_empty() {
            return div().child(empty_state(
                theme,
                Icon::Folder,
                "No library folders",
                "Add a folder in Settings and Seiton will match episodes to your list.",
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(section_title(theme, "Library folders"))
            .children(folders.into_iter().map(|f| {
                div()
                    .text_size(px(layout::TEXT_BODY))
                    .text_color(theme.text_muted)
                    .child(f.display().to_string())
            }))
    }
}
