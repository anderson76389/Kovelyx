//! Accessibility names and roles only; never provide the contents of an input.
use gpui::{Div, Role, Stateful, prelude::*};

#[derive(Clone, Copy)]
pub(super) enum AuthFieldKind {
    Email,
    Password,
}

pub(super) fn input(node: Stateful<Div>, kind: AuthFieldKind) -> Stateful<Div> {
    node.role(match kind {
        AuthFieldKind::Email => Role::EmailInput,
        AuthFieldKind::Password => Role::PasswordInput,
    })
}

pub(super) fn heading(node: Div, label: &'static str) -> Stateful<Div> {
    node.id("auth-form-heading").role(Role::Heading).aria_label(label)
}
