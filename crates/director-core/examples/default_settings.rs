//! Prints the default settings as JSON. Used by ui/tests/ui_test.py to drive the UI with realistic data.
fn main() {
    let s = director_core::config::Settings::default();
    println!(
        "{}",
        serde_json::to_string_pretty(&s).expect("settings serialize")
    );
}
