use dioxus::prelude::*;

use crate::auth::{self, SignInOutcome};
use crate::state::{SESSION, SETTINGS};

/// Shows the Recap sign-in state with a sign in / sign out action.
#[component]
pub fn SignInButton() -> Element {
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let signed_in = SESSION.read().is_some();

    let sign_in = move |_| {
        busy.set(true);
        error.set(None);
        // The window can outlive this component, so writes must tolerate a dropped signal.
        auth::open_signin_window(SETTINGS.peek().host.clone(), move |outcome| {
            if let Ok(mut b) = busy.try_write() {
                *b = false;
            }
            match outcome {
                SignInOutcome::Done(session) => *SESSION.write() = Some(session),
                SignInOutcome::Closed => {}
                SignInOutcome::Failed(msg) => {
                    if let Ok(mut e) = error.try_write() {
                        *e = Some(msg);
                    }
                }
            }
        });
    };

    rsx! {
        div { class: "signin",
            if signed_in {
                span { class: "signin-state ok", "Signed in to Recap" }
                button { class: "linkish", r#type: "button", onclick: move |_| auth::sign_out(), "Sign out" }
            } else {
                button {
                    class: "primary",
                    r#type: "button",
                    disabled: busy(),
                    onclick: sign_in,
                    if busy() { "Waiting for sign-in..." } else { "Sign in to Recap" }
                }
            }
            if let Some(msg) = error() {
                small { class: "err", role: "alert", "{msg}" }
            }
        }
    }
}
