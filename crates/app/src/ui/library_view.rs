use dioxus::prelude::*;

#[component]
pub fn LibraryView() -> Element {
    rsx! {
        super::ComingSoon {
            title: "Library".to_string(),
            blurb: "Your saved lectures will be listed here.".to_string(),
        }
    }
}
