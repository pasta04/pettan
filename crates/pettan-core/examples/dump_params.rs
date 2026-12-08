//! Prints the adjustment parameter table as JSON (spec 01 §6.1), for the Stream Deck plugin.

fn main() {
    let json = serde_json::to_string_pretty(&pettan_core::params::table_json()).expect("serialisable");
    println!("{json}");
}
