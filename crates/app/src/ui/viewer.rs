use dioxus::prelude::*;

#[component]
pub fn ViewerView(id: String) -> Element {
    rsx! {
        super::ComingSoon { title: "Lecture".to_string(), blurb: format!("The interactive study document will open here. (lecture {id})") }
    }
}
