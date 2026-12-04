//! Providers: sign in to model providers (OAuth or API key) without a terminal.
//! This file keeps the view's types and constructor; children add `impl`s.

use std::path::PathBuf;

use gentle_core::backend::Backend;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use pi_rpc::{AuthPrompt, LoginHelper, ProviderInfo};

use crate::shared::language;

mod flow_view;
mod list;
mod login;
mod render;

pub enum ProvidersEvent {
    Close,
    /// Credentials changed; sessions should reload their models.
    Changed,
    /// Agents run in a backend: sign in there, in a terminal in this folder
    /// with this command typed (`gentle-shell`, then `/login`).
    Terminal(PathBuf, String),
}

struct Flow {
    provider: String,
    log: Vec<String>,
    auth_url: Option<(String, Option<String>)>,
    device: Option<(String, String)>,
    prompt: Option<(u64, AuthPrompt)>,
    finished: Option<Result<(), String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Manage,
    Login,
    Logout,
}

pub struct ProvidersView {
    mode: Mode,
    pending_logout: Option<ProviderInfo>,
    helper: Option<LoginHelper>,
    error: Option<String>,
    providers: Vec<ProviderInfo>,
    filter: Entity<InputState>,
    answer: Entity<InputState>,
    secret: Entity<InputState>,
    flow: Option<Flow>,
    /// The keyboard cursor in a sign-in choice (`Select` prompt); it starts
    /// on the provider's default option.
    option_cursor: usize,
    /// Takes the keyboard while a sign-in choice is shown, so its arrows,
    /// Enter, 1–9 and Esc land here.
    focus: FocusHandle,
    /// Where the folder's agents run, when not on this computer: they sign in
    /// there (`/login` in a terminal), not with this computer's helper.
    remote: Option<(PathBuf, String)>,
    _io: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ProvidersEvent> for ProvidersView {}

impl ProvidersView {
    pub fn new(cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let backend = crate::features::backend::for_tab(&cwd);
        Self::with_backend(cwd, backend, Mode::Manage, window, cx)
    }

    /// The command uses the originating agent's backend, even if the saved
    /// backend for newly opened agents has since changed.
    pub(crate) fn for_command(
        cwd: PathBuf,
        backend: Backend,
        logout: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mode = if logout { Mode::Logout } else { Mode::Login };
        Self::with_backend(cwd, backend, mode, window, cx)
    }

    fn with_backend(
        cwd: PathBuf,
        backend: Backend,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(language::text(cx, "providers.search.placeholder"))
        });
        let answer = cx.new(|cx| InputState::new(window, cx));
        let secret = cx.new(|cx| InputState::new(window, cx).masked(true));
        let submit_on_enter = |this: &mut Self,
                               _: &Entity<InputState>,
                               event: &InputEvent,
                               window: &mut Window,
                               cx: &mut Context<Self>| {
            if let InputEvent::PressEnter { .. } = event {
                this.submit_answer(window, cx);
            }
        };
        let subscriptions = vec![
            cx.subscribe_in(&secret, window, submit_on_enter),
            cx.subscribe_in(&filter, window, |_, _, _: &InputEvent, _, cx| cx.notify()),
            cx.subscribe_in(&answer, window, submit_on_enter),
        ];
        let mut this = Self {
            mode,
            pending_logout: None,
            helper: None,
            error: None,
            providers: Vec::new(),
            filter,
            answer,
            secret,
            flow: None,
            option_cursor: 0,
            focus: cx.focus_handle(),
            remote: None,
            _io: Task::ready(()),
            _subscriptions: subscriptions,
        };
        match backend {
            Backend::Local => this.start(cwd, window, cx),
            choice => this.remote = Some((cwd, choice.label())),
        }
        this
    }
}
