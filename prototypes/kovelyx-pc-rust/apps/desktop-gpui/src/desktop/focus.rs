//! Native input focus stays with the actual field, not a transient layout node. The same
//! focus handle drives Tab, IME delivery, pointer selection and assistive activation.
use super::*;
use gpui::{FocusHandle, Subscription};
pub(super) struct Inputs {
    handles: Vec<(Field, FocusHandle)>,
    _listeners: Vec<Subscription>,
}
impl Inputs {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Player>) -> Self {
        let mut handles = vec![];
        let mut listeners = vec![];
        let form = (0..FORM as u8).map(Field::Form);
        let own = [
            Field::ServerAddress,
            Field::ServerUsername,
            Field::ServerPassword,
            Field::SettingText,
            Field::SettingSecret,
            Field::SettingArea,
            Field::SettingsSearch,
            Field::HomeDisplayName,
            Field::CloudLibrarySearch,
            Field::ThemeColor,
            Field::PartyCode,
            Field::PartyMessage,
            Field::PlaybackPartyMessage,
            Field::SegmentStart,
            Field::SegmentEnd,
            Field::Email,
            Field::Password,
            Field::Pin,
            Field::Search,
            Field::Addon,
            Field::PluginRepository,
            Field::Name,
            Field::ProfileAvatar,
            Field::MetadataKey,
        ];
        for field in own.into_iter().chain(form) {
            let handle = cx.focus_handle().tab_index(0).tab_stop(true);
            // The window tells while it is still drawing, when a change does not draw it again.
            let redraw = |window: &mut Window, cx: &mut Context<Player>| {
                window.defer(cx, |window, _| window.refresh());
            };
            listeners.push(cx.on_focus(&handle, window, move |v, window, cx| {
                if let Some(a) = v.desktop.as_mut()
                    && a.fields.focus != Some(field)
                {
                    a.fields.focus_on(field);
                    // It has the focus already, and may have lost it again when it is drawn.
                    a.fields.pending_focus.set(false);
                    redraw(window, cx);
                }
            }));
            listeners.push(cx.on_blur(&handle, window, move |v, window, cx| {
                if let Some(a) = v.desktop.as_mut()
                    && a.fields.focus == Some(field)
                {
                    a.fields.focus = None;
                    a.fields.marked = None;
                    a.fields.pending_focus.set(false);
                    redraw(window, cx);
                }
            }));
            handles.push((field, handle));
        }
        Self {
            handles,
            _listeners: listeners,
        }
    }
    pub(super) fn selected(&self, window: &Window) -> Option<Field> {
        self.handles
            .iter()
            .find(|(_, handle)| handle.is_focused(window))
            .map(|(field, _)| *field)
    }
    pub(super) fn handle(&self, field: Field) -> Option<FocusHandle> {
        self.handles
            .iter()
            .find(|(f, _)| *f == field)
            .map(|(_, h)| h.clone())
    }
}

// Native focus notifications can be deferred by assistive or offscreen backends. Resolve the
// actual tab-stop handle at the end of traversal, before GPUI delivers the next IME event.
impl Desktop {
    pub(super) fn sync_tab_input(&mut self, window: &Window) {
        let selected = self
            .input_handles
            .as_ref()
            .and_then(|handles| handles.selected(window));
        if self.fields.focus != selected {
            if let Some(field) = selected {
                self.fields.focus_on(field);
            } else {
                self.fields.focus = None;
                self.fields.marked = None;
                *self.fields.layout.borrow_mut() = None;
            }
        }
        self.fields.pending_focus.set(false);
    }
}
