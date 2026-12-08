use dioxus::prelude::*;

#[component]
pub fn JobView(id: String) -> Element {
    rsx! {
        super::ComingSoon { title: "Job".to_string(), blurb: format!("Lecture progress will appear here. (lecture {id})") }
    }
}
