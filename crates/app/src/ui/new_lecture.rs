use dioxus::prelude::*;

#[component]
pub fn NewLectureView() -> Element {
    rsx! {
        super::ComingSoon {
            title: "New lecture".to_string(),
            blurb: "Paste a Panopto link to turn a lecture into a study document.".to_string(),
        }
        super::SignInButton {}
    }
}
